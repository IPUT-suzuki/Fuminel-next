#!/usr/bin/env bash
# 同期の試験に使うサーバーを動かす。鍵はそのつど作り、残さない。止めるときは services.sh down。
# 名前（database など）を渡すと、それだけを動かす。
set -euo pipefail
cd "$(dirname "$0")"

FUMINEL_TEST_JWT_KEYS=$(node -e '
  const { privateKey } = crypto.generateKeyPairSync("ec", { namedCurve: "P-256" })
  const key = { ...privateKey.export({ format: "jwk" }), kid: crypto.randomUUID(), alg: "ES256", use: "sig" }
  console.log(JSON.stringify([{ ...key, key_ops: ["sign", "verify"] }]))
')
export FUMINEL_TEST_JWT_KEYS

if [ "${1:-up}" = down ]; then
  docker compose -f services.yml down
else
  docker compose -f services.yml up --detach --wait "$@"
fi
