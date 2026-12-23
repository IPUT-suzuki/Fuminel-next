// クラウドの試験に使うもの。サーバーは services.sh で先に動かす。

import { createServer } from 'node:http'
import { once } from 'node:events'

const AUTH = 'http://127.0.0.1:55440'
const MAIL = 'http://127.0.0.1:55441'
/** services.yml の `GOTRUE_JWT_ISSUER` と同じ所。 */
const PORT = 55442

export const env = {
  FUMINEL_SUPABASE_URL: `http://127.0.0.1:${PORT}`,
  FUMINEL_SUPABASE_KEY: 'sb_publishable_test',
  FUMINEL_DATABASE_URL: 'postgres://postgres:test@127.0.0.1:55439/postgres',
}

/** Supabase の入口の代わり。`/auth/v1` を外して、ログインのサーバーに渡す。 */
export async function gateway() {
  const cors = {
    'access-control-allow-origin': '*',
    'access-control-allow-headers': 'apikey, authorization, content-type',
  }
  const server = createServer(async (request, response) => {
    if (request.method === 'OPTIONS') return response.writeHead(204, cors).end()
    const body = await new Response(request).text()
    const { authorization = '' } = request.headers
    const answer = await fetch(AUTH + request.url.replace('/auth/v1', ''), {
      method: request.method,
      headers: { authorization, 'content-type': 'application/json' },
      body: request.method === 'POST' ? body : undefined,
    })
    response.writeHead(answer.status, { ...cors, 'content-type': 'application/json' })
    response.end(await answer.text())
  })
  server.listen(PORT, '127.0.0.1')
  await once(server, 'listening')
  return server
}

/** `address` に届いた、`nth` 通目のメールの番号。まだなら `undefined`。 */
export async function code(address, nth) {
  const query = encodeURIComponent(`to:${address}`)
  const { messages } = await (await fetch(`${MAIL}/api/v1/search?query=${query}`)).json()
  return messages.at(-nth)?.Snippet.match(/\d{6}/)[0]
}

/**
 * 画面は絵なので、復元コードと、確かめる語の場所を読めない。
 * コピーした24語を `copied` に残し、確かめる語を1番目から3番目に決める。
 */
export function reveal() {
  // 開く前の空のページには、クリップボードが無い。
  if (!navigator.clipboard) return
  const random = Crypto.prototype.getRandomValues
  let place = 0
  Crypto.prototype.getRandomValues = function (array) {
    if (array.length !== 1) return random.call(this, array)
    array[0] = place++ % 3
    return array
  }
  const keep = async (text) => void (globalThis.copied = text)
  navigator.clipboard.writeText = keep
  navigator.clipboard.write = async ([item]) => keep(await (await item.getType('text/plain')).text())
}
