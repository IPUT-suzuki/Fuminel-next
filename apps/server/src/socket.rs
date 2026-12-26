//! 端末との1本の接続。

use std::{
    pin::pin,
    sync::{Arc, atomic::Ordering},
    time::Duration,
};

use axum::{
    body::Bytes,
    extract::ws::{Message, WebSocket},
};
use fuminel_crypto::{random, verify};
use fuminel_protocol::{
    ALIVE_SECONDS, CHUNK, Joiner, LARGEST, PAIRING_SECONDS, Refusal, SIGN_HELLO, ToClient,
    ToServer, VERSION, encode, pieces, signed,
};
use tokio::{
    sync::{Semaphore, watch},
    time::{Instant, interval_at, sleep, timeout},
};

use crate::{
    doors::Door,
    hub::{Hub, Leave, Parcel, Seat},
    meter::Meter,
    turn::turned,
};

/// ログインの印を送ってくるまで待つ長さ。
const GREETING: Duration = Duration::from_secs(10);
/// かたまりを1つ送り終えるまで待つ長さ。
const SENDING: Duration = Duration::from_secs(30);
/// 分けて送られているものの、次のかたまりを待つ長さ。
const NEXT: Duration = Duration::from_secs(60);
/// 分けて送られているものを、すべて受け取るまで待つ長さ。いちばん大きいもの（32MiB）でも、
/// 1秒に 40KiB ほど送れる回線なら間に合う。
const WHOLE: Duration = Duration::from_secs(15 * 60);
/// 口が閉じてから、扱っている途中のものを待つ長さ。
const CLOSING: Duration = Duration::from_secs(5);
/// 承認される前に送れる大きさ。
const SMALL: usize = 32 << 10;

/// `door` は、ログインを確かめるまでの枠。確かめたら `inside` の枠に移す。`open` が `false` になったら切る。
pub async fn serve(
    mut socket: WebSocket,
    hub: Arc<Hub>,
    door: Door,
    inside: Arc<Semaphore>,
    mut open: watch::Receiver<bool>,
) {
    let greeting = tokio::select! {
        greeting = greet(&mut socket, &hub) => greeting,
        () = turned(&mut open, false) => return,
    };
    let mut seat = match greeting {
        Some(Ok(seat)) => seat,
        Some(Err(leave)) => return refuse(&mut socket, leave).await,
        // 何も言わずに切れたか、遅すぎる。
        None => return,
    };
    drop(door);
    let Ok(_inside) = inside.try_acquire() else {
        refuse(&mut socket, Leave::Refused(Refusal::TooMany)).await;
        return hub.leave(seat).await;
    };
    let mut closed = open.clone();
    let talking = async {
        if let Err(leave) = talk(&mut socket, &hub, &mut seat, &mut open).await {
            refuse(&mut socket, leave).await;
        }
    };
    // 1本が動けなくなっても、口を開き直すのを待たせない。
    let late = async {
        turned(&mut closed, false).await;
        sleep(CLOSING).await;
    };
    tokio::select! {
        () = talking => {}
        () = late => {}
    }
    hub.leave(seat).await;
}

/// ログインと、端末の証明を確かめる。
async fn greet(socket: &mut WebSocket, hub: &Hub) -> Option<Result<Seat, Leave>> {
    let nonce: [u8; 32] = random();
    let refused = |refusal| Some(Err(Leave::Refused(refusal)));
    let asking = async {
        send(socket, &encode(&ToClient::Challenge(nonce))).await?;
        let mut joiner = Joiner::default();
        loop {
            match joiner.join(&receive(socket).await?, SMALL) {
                Ok(None) => {}
                Ok(Some(hello)) => return Some(Ok(hello)),
                Err(refusal) => return Some(Err(refusal)),
            }
        }
    };
    // このあとの、データベースを待つ間は数えない。一斉につながったときに、確かめかけたものを捨てないようにする。
    let hello = match timeout(GREETING, asking).await.ok()?? {
        Ok(hello) => hello,
        Err(refusal) => return refused(refusal),
    };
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
    let Some(login) = hub.login.check(&token).await else {
        return refused(Refusal::Login);
    };
    let account = login.account;
    // つなぐたびにデータベースに尋ねるので、その前に確かめる。
    if !hub.quotas.knock(&login.id) {
        return refused(Refusal::TooMany);
    }
    if let Some((id, signature)) = &device {
        let public = match hub.store.device(&account, *id).await {
            Ok(Some(public)) => public,
            Ok(None) => {
                return match hub.store.is_removed(&account, *id).await {
                    Ok(true) => refused(Refusal::Removed),
                    Ok(false) => refused(Refusal::Unknown),
                    Err(error) => Some(Err(error.into())),
                };
            }
            Err(error) => return Some(Err(error.into())),
        };
        let message = signed(&nonce, &account, *id, &public);
        if !verify(&public, SIGN_HELLO, &message, signature) {
            return refused(Refusal::Unknown);
        }
    }
    let device = device.map(|(id, _)| id);
    Some(hub.enter(login, device, token, nonce).await)
}

/// 切れるまで、届いたものを扱い、送るものを送る。
async fn talk(
    socket: &mut WebSocket,
    hub: &Hub,
    seat: &mut Seat,
    open: &mut watch::Receiver<bool>,
) -> Result<(), Leave> {
    let known = seat.device.is_some();
    let (mut meter, limit, longest) = match known {
        // 印が切れたら切る。端末は、新しい印でつなぎ直す。
        true => (Meter::known(), LARGEST, seat.login.left()),
        false => (
            Meter::stranger(),
            SMALL,
            seat.login.left().min(Duration::from_secs(PAIRING_SECONDS)),
        ),
    };
    let mut joiner = Joiner::default();
    // 分けて送られているものが使っている枠と、すべて受け取る期限と、次のかたまりを待つ期限。
    let (mut held, mut whole, mut due) = (Vec::new(), None, None);
    let every = Duration::from_secs(ALIVE_SECONDS);
    let mut alive = interval_at(Instant::now() + every, every);
    let end = tokio::time::sleep(longest);
    tokio::pin!(end);
    let mut closing = false;
    loop {
        let parcel = tokio::select! {
            // 切る前に、送り残しを送る。
            biased;
            () = turned(open, false) => return Ok(()),
            Some(parcel) = seat.out.recv(), if !seat.cut.load(Ordering::Relaxed) => parcel,
            () = seat.close.notified(), if !closing => return Ok(()),
            () = std::future::ready(()), if closing => return Ok(()),
            () = &mut end => return Ok(()),
            () = tokio::time::sleep_until(due.unwrap_or_else(Instant::now)), if due.is_some() => {
                return Ok(());
            }
            _ = alive.tick() => {
                if send(socket, &encode(&ToClient::Alive)).await.is_none() {
                    return Ok(());
                }
                continue;
            }
            chunk = receive(socket) => {
                let Some(chunk) = chunk else { return Ok(()) };
                meter.take(chunk.len()).await;
                // 続きのあるかたまりは、いつもいっぱいまで入っている。小さく刻んで、枠を長く使わせない。
                let more = chunk.first() == Some(&1);
                if more && chunk.len() != CHUNK + 1 {
                    return Err(Leave::Refused(Refusal::Broken));
                }
                let now = Instant::now();
                due = more.then(|| (*whole.get_or_insert(now + WHOLE)).min(now + NEXT));
                if more || !held.is_empty() {
                    let space = seat.coming.take(chunk.len());
                    held.push(space.ok_or(Leave::Refused(Refusal::TooMany))?);
                }
                if let Some(message) = joiner.join(&chunk, limit).map_err(Leave::Refused)? {
                    drop(chunk);
                    // 送りすぎて待っている間に、印が切れた。
                    if seat.login.left().is_zero() {
                        return Ok(());
                    }
                    hub.take(seat, message).await?;
                    held.clear();
                    whole = None;
                }
                continue;
            }
            // すぐ流す文は、受け取るものも、ほかに送るものも無いときに送る。続けて流れてきても、保存を待たせない。
            parcel = seat.flows.next(seat.id) => parcel,
        };
        let Parcel { bytes, space } = parcel;
        let mut sending = pin!(send(socket, &bytes));
        let sent = loop {
            tokio::select! {
                sent = &mut sending => break sent,
                () = turned(open, false) => return Ok(()),
                () = &mut end => return Ok(()),
                () = seat.close.notified() => {
                    if seat.cut.load(Ordering::Relaxed) {
                        return Ok(());
                    }
                    // 送り終えてから切る。
                    closing = true;
                }
            }
        };
        drop(space);
        if sent.is_none() {
            return Ok(());
        }
        alive.reset();
    }
}

async fn refuse(socket: &mut WebSocket, leave: Leave) {
    match leave {
        Leave::Refused(refusal) => {
            send(socket, &encode(&ToClient::Refused(refusal))).await;
        }
        Leave::Trouble(error) => eprintln!("接続を切りました：{error}"),
    }
}

/// 大きなものは分けて送る。遅い回線でも、少しずつ届いていれば待つ。
async fn send(socket: &mut WebSocket, bytes: &[u8]) -> Option<()> {
    for piece in pieces(bytes) {
        let sending = socket.send(Message::Binary(piece.into()));
        timeout(SENDING, sending).await.ok()?.ok()?;
    }
    Some(())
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
