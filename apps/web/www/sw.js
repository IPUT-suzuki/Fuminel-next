// オフラインでも Fuminel を開けるように、画面のファイルを端末に残す。
// VERSION と FILES は build.sh が書き込む。
const VERSION = 'fuminel-{{version}}'
/** このアプリの、これまでのキャッシュの名前。初めの頃は、版だけを名前にしていた。 */
const OURS = /^(fuminel-)?[0-9a-f]{16}$/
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

addEventListener('activate', (event) => {
  event.waitUntil(
    (async () => {
      const old = (await caches.keys()).filter((name) => OURS.test(name) && name !== VERSION)
      await Promise.all(old.map((name) => caches.delete(name)))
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
  if (request.mode === 'navigate') event.respondWith(page(request))
  else if (/^\/(app|fonts)-/.test(url.pathname)) event.respondWith(file(request))
})
