//! 端末との1本の接続。

use std::{sync::Arc, time::Duration};

use axum::{
    body::Bytes,
    extract::ws::{Message, WebSocket},
};
use fuminel_crypto::{random, verify};
use fuminel_protocol::{
    ALIVE_SECONDS, Joiner, LARGEST, PAIRING_SECONDS, Refusal, SIGN_HELLO, ToClient, ToServer,
    VERSION, encode, signed,
};
use tokio::{
    sync::{OwnedSemaphorePermit, Semaphore},
    time::{Instant, interval_at, timeout},
};

use crate::{
    hub::{Hub, Leave, Parcel, Seat},
    meter::Meter,
};

/// ログインの印を送ってくるまで待つ長さ。
const GREETING: Duration = Duration::from_secs(10);
/// 1つ送り終えるまで待つ長さ。
const SENDING: Duration = Duration::from_secs(30);
/// これだけたったら、ログインを確かめ直すために切る。端末はつなぎ直す。
const LONGEST: Duration = Duration::from_secs(12 * 60 * 60);
/// 承認される前に送れる大きさ。
const SMALL: usize = 32 << 10;

/// `door` は、ログインを確かめるまでの枠。確かめたら `inside` の枠に移す。
pub async fn serve(
    mut socket: WebSocket,
    hub: Arc<Hub>,
    door: OwnedSemaphorePermit,
    inside: Arc<Semaphore>,
) {
    let mut seat = match timeout(GREETING, greet(&mut socket, &hub)).await {
        Ok(Some(Ok(seat))) => seat,
        Ok(Some(Err(leave))) => return refuse(&mut socket, leave).await,
        // 何も言わずに切れたか、遅すぎる。
        Ok(None) | Err(_) => return,
    };
    drop(door);
    let Ok(_inside) = inside.try_acquire() else {
        refuse(&mut socket, Leave::Refused(Refusal::TooMany)).await;
        return hub.leave(seat).await;
    };
    if let Err(leave) = talk(&mut socket, &hub, &mut seat).await {
        refuse(&mut socket, leave).await;
    }
    hub.leave(seat).await;
}

/// ログインと、端末の証明を確かめる。
async fn greet(socket: &mut WebSocket, hub: &Hub) -> Option<Result<Seat, Leave>> {
    let nonce: [u8; 32] = random();
    send(socket, encode(&ToClient::Challenge(nonce))).await?;
    let mut joiner = Joiner::default();
    let hello = loop {
        match joiner.join(&receive(socket).await?, SMALL) {
            Ok(None) => {}
            Ok(Some(hello)) => break hello,
            Err(refusal) => return Some(Err(Leave::Refused(refusal))),
        }
    };
    let refused = |refusal| Some(Err(Leave::Refused(refusal)));
    let ToServer::Hello {
        version,
        token,
        device,
    } = hello
    else {
        return refused(Refusal::Broken);
    };
    if version != VERSION {
        return refused(Refusal::Version);
    }
    let Some(account) = hub.login.check(&token).await else {
        return refused(Refusal::Login);
    };
    if let Some((id, signature)) = &device {
        let public = match hub.store.device(&account, *id).await {
            Ok(Some(public)) => public,
            Ok(None) => return refused(Refusal::Removed),
            Err(error) => return Some(Err(error.into())),
        };
        let message = signed(&nonce, &account, *id, &public);
        if !verify(&public, SIGN_HELLO, &message, signature) {
            return refused(Refusal::Removed);
        }
    }
    let device = device.map(|(id, _)| id);
    Some(hub.enter(account, device, token, nonce).await)
}

/// 切れるまで、届いたものを扱い、送るものを送る。
async fn talk(socket: &mut WebSocket, hub: &Hub, seat: &mut Seat) -> Result<(), Leave> {
    let known = seat.device.is_some();
    let (mut meter, limit, longest) = match known {
        true => (Meter::known(), LARGEST, LONGEST),
        false => (
            Meter::stranger(),
            SMALL,
            Duration::from_secs(PAIRING_SECONDS),
        ),
    };
    let mut joiner = Joiner::default();
    let every = Duration::from_secs(ALIVE_SECONDS);
    let mut alive = interval_at(Instant::now() + every, every);
    let end = tokio::time::sleep(longest);
    tokio::pin!(end);
    loop {
        tokio::select! {
            // 切る前に、送り残しを送る。
            biased;
            Some(Parcel { bytes, space }) = seat.out.recv() => {
                alive.reset();
                let sent = send(socket, bytes).await;
                drop(space);
                if sent.is_none() {
                    return Ok(());
                }
            }
            () = seat.close.notified() => return Ok(()),
            () = &mut end => return Ok(()),
            _ = alive.tick() => {
                if send(socket, encode(&ToClient::Alive)).await.is_none() {
                    return Ok(());
                }
            }
            chunk = receive(socket) => {
                let Some(chunk) = chunk else { return Ok(()) };
                meter.take(chunk.len()).await;
                if let Some(message) = joiner.join(&chunk, limit).map_err(Leave::Refused)? {
                    hub.take(seat, message).await?;
                }
            }
        }
    }
}

async fn refuse(socket: &mut WebSocket, leave: Leave) {
    match leave {
        Leave::Refused(refusal) => {
            send(socket, encode(&ToClient::Refused(refusal))).await;
        }
        Leave::Trouble(error) => eprintln!("接続を切りました：{error}"),
    }
}

async fn send(socket: &mut WebSocket, bytes: Vec<u8>) -> Option<()> {
    let sending = socket.send(Message::Binary(bytes.into()));
    timeout(SENDING, sending).await.ok()?.ok()
}

/// 次に届いたもの。切れたら `None`。
async fn receive(socket: &mut WebSocket) -> Option<Bytes> {
    loop {
        match socket.recv().await?.ok()? {
            Message::Binary(bytes) => return Some(bytes),
            Message::Ping(_) | Message::Pong(_) => {}
            Message::Text(_) | Message::Close(_) => return None,
        }
    }
}
