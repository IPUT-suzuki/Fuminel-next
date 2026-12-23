// オフラインでも Fuminel を開けるように、画面のファイルを端末に残す。
// VERSION と FILES は build.sh が書き込む。
const VERSION = 'fuminel-{{version}}'
/** 画面を開くアドレス。 */
const ENTRY = new URL('./', location.href).pathname
const FILES = {{files}}
/** つながりが遅いとき、これだけ待ったら残してあるページを開く。 */
const PATIENCE = 1500

addEventListener('install', (event) => {
  event.waitUntil(
    (async () => {
      const cache = await caches.open(VERSION)
      await cache.addAll(FILES)
      await skipWaiting()
    })(),
  )
})

/** このアプリのキャッシュか。初めの頃は、版だけを名前にしていたので、中のファイルも見る。 */
async function isOurs(name) {
  if (/^fuminel-[0-9a-f]{16}$/.test(name)) return true
  if (!/^[0-9a-f]{16}$/.test(name)) return false
  const files = await (await caches.open(name)).keys()
  return files.some(({ url }) => /\/app-[0-9a-f]{16}\/fuminel_web\.js$/.test(url))
}

addEventListener('activate', (event) => {
  event.waitUntil(
    (async () => {
      const old = (await caches.keys()).filter((name) => name !== VERSION)
      await Promise.all(old.map(async (name) => (await isOurs(name)) && caches.delete(name)))
      await clients.claim()
    })(),
  )
})

async function page(request) {
  const kept = await caches.match('./', { cacheName: VERSION })
  const fresh = fetch(request)
  if (!kept) return fresh
  // サーバーが止まっていて、間にあるものがエラーを返すこともある。
  const whole = fresh.then((response) => (response.status < 500 ? response : kept))
  const late = new Promise((resolve) => setTimeout(resolve, PATIENCE, kept))
  return Promise.race([whole.catch(() => kept), late])
}

/** 名前に中身の印が付いているので、残してあればそのまま使う。 */
async function file(request) {
  const kept = await caches.match(request, { cacheName: VERSION })
  if (kept) return kept
  const response = await fetch(request)
  if (response.ok) {
    const cache = await caches.open(VERSION)
    await cache.put(request, response.clone())
  }
  return response
}

addEventListener('fetch', (event) => {
  const { request } = event
  const url = new URL(request.url)
  if (request.method !== 'GET' || url.origin !== location.origin) return
  if (request.mode === 'navigate') {
    // 残したページのファイルは、入口から見た場所で書いてある。
    if (url.pathname === ENTRY) event.respondWith(page(request))
  } else if (/^\/(app|fonts)-/.test(url.pathname)) event.respondWith(file(request))
})
