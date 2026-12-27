// オフラインでも Fuminel を開けるように、画面のファイルを端末に残す。
// VERSION、FONTS、FILES は build.sh が書き込む。
const VERSION = 'fuminel-{{version}}'
/** 書体を残す所。書体が変わらなければ、版が替わっても、出たときに読んだものを使い続ける。 */
const FONTS = 'fuminel-{{fonts}}'
/** 画面を開くアドレス。 */
const ENTRY = new URL('./', location.href).pathname
const FILES = {{files}}
const isFont = (path) => path.startsWith('fonts-')
/** つながりが遅いとき、これだけ待ったら残してあるページを開く。 */
const PATIENCE = 1500

addEventListener('install', (event) => {
  event.waitUntil(
    (async () => {
      const [files, fonts] = await Promise.all([VERSION, FONTS].map((name) => caches.open(name)))
      await files.addAll(FILES.filter((path) => !isFont(path)))
      await Promise.all(FILES.filter(isFont).map(async (path) => (await fonts.match(path)) ?? fonts.add(path)))
      await skipWaiting()
    })(),
  )
})

/** このアプリのキャッシュか。初めの頃は、版だけを名前にしていたので、中のファイルも見る。 */
async function isOurs(name) {
  if (/^fuminel-(fonts-)?[0-9a-f]{16}$/.test(name)) return true
  if (!/^[0-9a-f]{16}$/.test(name)) return false
  const files = await (await caches.open(name)).keys()
  return files.some(({ url }) => /\/app-[0-9a-f]{16}\/fuminel_web\.js$/.test(url))
}

addEventListener('activate', (event) => {
  event.waitUntil(
    (async () => {
      const old = (await caches.keys()).filter((name) => name !== VERSION && name !== FONTS)
      await Promise.all(old.map(async (name) => (await isOurs(name)) && caches.delete(name)))
      await clients.claim()
    })(),
  )
})

async function page(request) {
  const kept = await caches.match('./', { cacheName: VERSION })
  const fresh = fetch(request)
  if (!kept) return fresh
  // サーバーが止まっていて、間にあるものがエラーを返すこともある。混んでいると、429 で断られる。
  const whole = fresh.then(({ status }) => (status >= 500 || status === 429 ? kept : fresh))
  const late = new Promise((resolve) => setTimeout(resolve, PATIENCE, kept))
  return Promise.race([whole.catch(() => kept), late])
}

/** 名前に中身の印が付いているので、残してあればそのまま使う。残し終えるのは待たず、端末に空きが無くても開ける。 */
async function file(event, cacheName) {
  const { request } = event
  const kept = await caches.match(request, { cacheName })
  if (kept) return kept
  const response = await fetch(request)
  if (response.ok) {
    const copy = response.clone()
    event.waitUntil(caches.open(cacheName).then((cache) => cache.put(request, copy)).catch(console.warn))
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
  } else if (/^\/app-/.test(url.pathname)) event.respondWith(file(event, VERSION))
  else if (/^\/fonts-/.test(url.pathname)) event.respondWith(file(event, FONTS))
})
