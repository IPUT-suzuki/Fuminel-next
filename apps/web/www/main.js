import { Disk } from './disk.js'
import { Keys } from './keys.js'
import * as net from './net.js'

const status = document.querySelector('#status')

function fail(error) {
  console.error(error)
  const title = document.createElement('h1')
  title.textContent = 'Fuminel を開けませんでした'
  const text = document.createElement('p')
  text.textContent = '接続を確認して、再読み込みしてください。'
  status.className = 'failed'
  status.replaceChildren(title, text)
}

// 開く途中の Rust の panic は、promise の外で起きることがある。
addEventListener('error', (event) => {
  if (status.isConnected) fail(event.error)
})

// 編集メニューや iPhone の3本指の「元に戻す」は、キーを押さずに来る。Fuminel の「元に戻す」に替える。
const UNDO = { historyUndo: false, historyRedo: true }
addEventListener(
  'beforeinput',
  (event) => {
    const shiftKey = UNDO[event.inputType]
    if (shiftKey === undefined) return
    event.preventDefault()
    event.stopPropagation()
    const metaKey = /Mac|iPhone|iPad/.test(navigator.userAgent)
    const key = { key: 'z', code: 'KeyZ', ctrlKey: !metaKey, metaKey, shiftKey }
    for (const type of ['keydown', 'keyup'])
      event.target.dispatchEvent(new KeyboardEvent(type, { ...key, bubbles: true, cancelable: true }))
  },
  true,
)

try {
  // 本体と日本語の書体は大きいので、並べて取る。書体を待たずに画面を開く。
  const wasm = fetch(new URL('./fuminel_web_bg.wasm', import.meta.url))
  const fonts = document.documentElement.dataset.fonts
  const gothic = fetch(`${fonts}/NotoSansCJKjp-Regular-Subset.otf`)
  gothic.catch(() => {})
  const loading = import('./fuminel_web.js').then(async (app) => {
    await app.default({ module_or_path: wasm })
    return app
  })
  loading.catch(() => {})
  const disk = new Disk()
  const { start, flush, is_failed, set_visible, setting_changed, written } = await loading
  disk.listen(written, () => flush().finally(() => location.reload()))
  addEventListener('storage', ({ key }) => key && setting_changed(key))
  start(fonts, gothic, disk, new Keys(), net, (error) => {
    if (error !== undefined) return fail(error)
    status.remove()
    // 画面を閉じる前に、必ず呼ばれるのはここだけ。
    addEventListener('visibilitychange', () => {
      set_visible(document.visibilityState !== 'hidden').catch(console.error)
    })
    addEventListener('pagehide', () => flush().catch(console.error))
    // 端末に残せていないときだけ、閉じる前に確かめる。
    addEventListener('beforeunload', (event) => {
      if (is_failed()) event.preventDefault()
    })
    // 並べた窓に移ってすぐ書いても、続きから書けるようにする。
    addEventListener('blur', () => flush().catch(console.error))
    // 空きが少なくなったときに、ブラウザが作品を消さないように頼む。
    navigator.storage?.persist?.()
    // オフラインでも開けるようにする。開くのを遅らせないように、開いてから残す。
    navigator.serviceWorker?.register('./sw.js').catch(console.warn)
  })
} catch (error) {
  fail(error)
}
