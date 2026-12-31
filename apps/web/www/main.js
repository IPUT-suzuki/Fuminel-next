import { Disk } from './disk.js'
import * as image from './image.js'
import { Keys } from './keys.js'
import * as net from './net.js'

const status = document.querySelector('#status')
// 開いたときのアドレスのまま読み直す。
status.querySelector('#again').onclick = (event) => {
  event.preventDefault()
  location.reload()
}

/** 画面の代わりに、わけと、再読み込みのボタンを出す。 */
function show(title, advice, reason = '') {
  const texts = { title, advice, reason }
  for (const [id, text] of Object.entries(texts)) status.querySelector(`#${id}`).textContent = text
  status.className = 'failed'
  delete document.documentElement.dataset.loading
  document.body.append(status)
}

/** 開けなかったわけに合わせて、できること。 */
function advice(error) {
  const text = String(error)
  if (error instanceof WebAssembly.CompileError || error instanceof WebAssembly.LinkError)
    return 'このブラウザでは動きません。ブラウザを新しくしてください。'
  if (/graphics/i.test(text))
    return 'このブラウザでは、画面を描けません。ブラウザを新しくするか、設定でハードウェア アクセラレーションを使うようにしてください。'
  if (/^(InvalidState|Security|Unknown|Quota\w*|Version|NotAllowed)Error/.test(text))
    return 'この端末に残したものを読めません。ブラウザの設定で、サイトのデータを残せるようにしてから、再読み込みしてください。'
  if (!navigator.onLine || /fetch|load|network|HTTP|サーバー/i.test(text))
    return '接続を確認して、再読み込みしてください。'
  return '再読み込みしてください。'
}

function fail(error) {
  console.error(error)
  show('Fuminel を開けませんでした', advice(error), `わけ：${error}`)
}

/** 開いたあとに Rust が panic するか、描けなくなった。書いても残らないか、見えないので、書かせない。 */
function stop() {
  show('Fuminel が止まりました', '再読み込みすると、この端末に残した所から続けられます。')
  // 書いている欄から、焦点を外す。
  status.querySelector('#again').focus({ focusVisible: false })
}

let opened = false
// Rust の panic は、起動の promise の外で起きることがある。
function caught(error) {
  if (opened && error instanceof WebAssembly.RuntimeError) stop()
  else if (!opened) fail(error)
}
addEventListener('error', (event) => caught(event.error))
addEventListener('unhandledrejection', ({ reason }) => {
  if (reason instanceof WebAssembly.RuntimeError) caught(reason)
})
// 画面を描けないときに、gpui が知らせる。
addEventListener('gpuigraphicslost', (event) => {
  event.preventDefault()
  if (event.detail.phase === 'draw') stop()
  else fail(event.detail.message)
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

// 変換している間のキーは、変換のもの。ショートカットを動かさない。
addEventListener(
  'keydown',
  (event) => {
    const held = event.ctrlKey || event.metaKey || event.altKey || /^F\d+$/.test(event.key)
    if (!event.isComposing || !held || /^(Control|Meta|Alt|Shift)$/.test(event.key)) return
    event.preventDefault()
    event.stopPropagation()
  },
  true,
)

try {
  // 本体と日本語の書体は大きいので、並べて取る。書体を待たずに画面を開くので、本体を先に取る。
  const wasm = fetch(new URL('./fuminel_web_bg.wasm', import.meta.url), { priority: 'high' })
  const fonts = document.documentElement.dataset.fonts
  const gothic = fetch(`${fonts}/NotoSansCJKjp-Regular-Subset.otf`, { priority: 'low' })
  gothic.catch(() => {})
  const loading = import('./fuminel_web.js').then(async (app) => {
    await app.default({ module_or_path: wasm })
    return app
  })
  loading.catch(() => {})
  const disk = new Disk()
  const { start, flush, is_failed, set_visible, setting_changed, written, receive_image } = await loading
  disk.listen(written, () => flush().finally(() => location.reload()))
  addEventListener('storage', ({ key }) => key && setting_changed(key))
  start(fonts, gothic, disk, new Keys(), net, image, (error) => {
    if (error !== undefined) return fail(error)
    image.listen(receive_image)
    opened = true
    if (status.className === 'failed') return
    status.remove()
    // 画面を閉じる前に、必ず呼ばれるのはここだけ。
    addEventListener('visibilitychange', () => {
      set_visible(document.visibilityState !== 'hidden').catch(console.error)
    })
    addEventListener('pagehide', () => flush().catch(console.error))
    // 「戻る」で来ると、離れたときの画面のまま出ることがある。Google へ移る途中で止まらないように、開き直す。
    addEventListener('pageshow', (event) => {
      if (event.persisted) location.reload()
    })
    // 端末に残せないか、控えられないときだけ、閉じる前に確かめる。`pagehide` では、もう止められない。
    addEventListener('beforeunload', (event) => {
      flush().catch(console.error)
      if (is_failed()) event.preventDefault()
    })
    // 並べた窓に移ってすぐ書いても、続きから書けるようにする。
    addEventListener('blur', () => flush().catch(console.error))
    // オフラインでも開けるようにする。開くのを遅らせないように、開いてから残す。
    navigator.serviceWorker?.register('./sw.js').catch(console.warn)
  })
} catch (error) {
  fail(error)
}
