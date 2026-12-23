// 2つのタブが同じ作品を別々に書くと、片方の中身が消える。開けるタブを1つにする。

const channel = new BroadcastChannel('fuminel')
/** 前のタブが応えないとき、これだけ待ったら取り上げる。 */
const PATIENCE = 3000
/** 読み込み直したあとに、すぐ前のタブから引き継ぐ印。 */
const TAKE = 'fuminel.take'

let letGo

/** このタブで使えるようにする。もう使っているタブがあれば `false`。 */
function claim(options) {
  return new Promise((resolve, reject) => {
    const held = navigator.locks.request('fuminel', options, (lock) => {
      resolve(lock !== null)
      return lock && new Promise((release) => (letGo = release))
    })
    held.catch(reject)
  })
}

async function take() {
  channel.postMessage(Date.now())
  const waited = new AbortController()
  const timer = setTimeout(() => waited.abort(), PATIENCE)
  try {
    await claim({ signal: waited.signal })
  } catch {
    await claim({ steal: true })
  }
  clearTimeout(timer)
}

function ask(status, text) {
  const button = document.createElement('button')
  button.textContent = 'このタブで使う'
  status.replaceChildren(text, document.createElement('br'), button)
  return new Promise((resolve) => (button.onclick = resolve))
}

/** このタブで使えるようになるまで待つ。 */
export async function open(status) {
  // 使えない古いブラウザでは、そのまま開く。
  if (!navigator.locks) return
  if (await claim({ ifAvailable: true })) return sessionStorage.removeItem(TAKE)
  // QR をカメラで読むと、新しいタブで開く。続けて承認できるように、聞かずに引き継ぐ。
  const scanned = location.hash.startsWith('#pair=')
  if (!scanned && !sessionStorage.getItem(TAKE)) await ask(status, 'ほかのタブで開いています。')
  sessionStorage.removeItem(TAKE)
  status.textContent = 'Fuminel を開いています…'
  await take()
}

/** ほかのタブで使うことになったら、残していない変更を残してから譲る。 */
export function giveWay(status, flush, disk) {
  channel.onmessage = async ({ data }) => {
    if (!letGo) return
    // 止まっていて応えるのが遅れたら、もう取り上げられている。書くと、あとから書いた中身が消える。
    const late = Date.now() - data > PATIENCE / 2
    if (late) disk.close()
    for (const element of document.body.children) element.inert = true
    status.inert = false
    document.activeElement?.blur()
    document.body.append(status)
    if (!late) await flush().catch(console.error)
    disk.close()
    letGo()
    letGo = undefined
    await ask(status, 'ほかのタブで開きました。')
    sessionStorage.setItem(TAKE, '1')
    location.reload()
  }
}
