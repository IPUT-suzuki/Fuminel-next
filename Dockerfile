# syntax=docker/dockerfile:1.10
# Web 版とサーバーを組み立てる。Coolify で使う。設定は docs/operations.md
FROM node:24-trixie-slim@sha256:fc3d17e5f2086c620cceb5410af6a7b1e44e6e3079865fbd991101784c896fe6 AS node

FROM rust:1.100.1-slim-trixie@sha256:bdf548b9314415469f081d13981d641e7720fb716ca288af2006993cdf8fd819 AS build
RUN apt-get update \
  && apt-get install -y --no-install-recommends ca-certificates git openssh-client \
  && rm -rf /var/lib/apt/lists/*
COPY --from=node /usr/local/bin/node /usr/local/bin/node
# Cargo.lock の wasm-bindgen と同じ版にする
ADD --checksum=sha256:9687f3bb551b9f66f37ed32a40d7913a00f7962db653054e56857bc306c3227f \
  https://github.com/wasm-bindgen/wasm-bindgen/releases/download/0.2.130/wasm-bindgen-0.2.130-x86_64-unknown-linux-musl.tar.gz /tmp/wasm-bindgen.tar.gz
RUN tar -xzf /tmp/wasm-bindgen.tar.gz -C /usr/local/bin --strip-components=1 --wildcards '*/wasm-bindgen'
WORKDIR /src
COPY rust-toolchain.toml .
RUN rustup toolchain install
COPY . .
# 同じ機械のほかのアプリを重くしないよう、同時に使う CPU を絞る
ENV CARGO_BUILD_JOBS=4
# 非公開の fuminel-gpui と fuminel-jlreq は、読み取り専用の鍵（base64）で取ってくる。鍵は残さず、組み立てる命令にも渡さない。
RUN --mount=type=secret,id=FUMINEL_GPUI_DEPLOY_KEY,env=GPUI_KEY,required \
    --mount=type=secret,id=FUMINEL_JLREQ_DEPLOY_KEY,env=JLREQ_KEY,required \
    --mount=type=tmpfs,target=/root/.ssh \
    --mount=type=cache,id=fuminel-next-registry,target=/usr/local/cargo/registry \
    --mount=type=cache,id=fuminel-next-git,target=/usr/local/cargo/git <<'SH'
set -eu
umask 077
echo 'github.com ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl' >~/.ssh/known_hosts
echo "$GPUI_KEY" | base64 -d >~/.ssh/fuminel-gpui
echo "$JLREQ_KEY" | base64 -d >~/.ssh/fuminel-jlreq
for name in fuminel-gpui fuminel-jlreq; do
  printf 'Host %s\n  HostName github.com\n  HostKeyAlias github.com\n  User git\n  IdentityFile ~/.ssh/%s\n  IdentitiesOnly yes\n' \
    "$name" "$name" >>~/.ssh/config
  git config --file ~/.ssh/gitconfig "url.ssh://$name/IPUT-suzuki/$name.insteadOf" "https://github.com/IPUT-suzuki/$name"
done
umask 022
GIT_CONFIG_GLOBAL=~/.ssh/gitconfig cargo fetch --locked
SH
RUN --mount=type=cache,id=fuminel-next-registry,target=/usr/local/cargo/registry \
    --mount=type=cache,id=fuminel-next-git,target=/usr/local/cargo/git \
    --mount=type=cache,id=fuminel-next-target,target=/src/target <<'SH'
set -eu
export CARGO_NET_OFFLINE=true
PROFILE=release ./apps/web/build.sh
cargo build --locked --release -p fuminel-server
mkdir /out
# target/site はリンクなので、指す先の中身を写す。
cp -rL target/site target/release/fuminel-server /out/
SH

FROM debian:trixie-slim@sha256:faa19aad47c2bab02ff384beff2e98af8a452d6a089015a639b502e123d48979
RUN apt-get update \
  && apt-get install -y --no-install-recommends curl \
  && rm -rf /var/lib/apt/lists/*
COPY apps/server/supabase-ca.crt /etc/fuminel/supabase-ca.crt
COPY --from=build /out /srv/fuminel
ENV FUMINEL_ADDR=0.0.0.0:80 FUMINEL_SITE=/srv/fuminel/site FUMINEL_DB_CA_CERT=/etc/fuminel/supabase-ca.crt
USER nobody
EXPOSE 80
HEALTHCHECK --interval=10s --timeout=3s --start-period=10s CMD curl -fsS -o /dev/null http://127.0.0.1/healthz
# 接続1本ごとにファイルを1つ開く。初めの上限（よくあるのは 1024）では足りないので、許される所まで上げる。
CMD ["sh", "-c", "ulimit -Sn $(ulimit -Hn); exec /srv/fuminel/fuminel-server"]
