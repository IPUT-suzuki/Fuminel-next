// サーバーとの通信と、アドレスと、ファイルを渡すこと。

/** Fuminel を開くアドレス。 */
export function address() {
  return location.origin + location.pathname
}

/** 開いたときの `?` か `#` より後ろを返し、アドレスから消す。残すと、読み直したときにもう一度使ってしまう。 */
export function arrival() {
  const rest = location.search + location.hash
  if (rest) history.replaceState(null, '', address())
  return rest
}

/**
 * 返事の番号と中身を返す。
 *
 * 入口にログインの要る所（Cloudflare Access）でも読めるように、同じサーバーには Cookie を付ける。
 * ほかのサーバーには付かない。
 */
export async function ask(url, headers, body) {
  const options = { headers: Object.fromEntries(headers), cache: 'no-store' }
  if (body !== undefined) Object.assign(options, { method: 'POST', body })
  const response = await fetch(url, options)
  return [response.status, await response.text()]
}

/** サーバーとの1本の接続。 */
export class Line {
  #socket

  /** 届いたら `hear` を、切れたら `end` を呼ぶ。つながったら `opened` が解決する。 */
  constructor(hear, end) {
    const url = new URL('/sync', location.href)
    url.protocol = url.protocol === 'https:' ? 'wss:' : 'ws:'
    this.#socket = new WebSocket(url)
    this.#socket.binaryType = 'arraybuffer'
    this.#socket.onmessage = ({ data }) => hear(new Uint8Array(data))
    this.opened = new Promise((resolve, reject) => {
      this.#socket.onopen = resolve
      this.#socket.onclose = () => {
        reject(new Error('サーバーにつながりません'))
        end()
      }
    })
    this.opened.catch(() => {})
  }

  send(bytes) {
    if (this.#socket.readyState === WebSocket.OPEN) this.#socket.send(bytes)
  }

  /** 送り終えてから切る。このあとは何も呼ばない。 */
  close() {
    this.#socket.onmessage = this.#socket.onclose = null
    this.#socket.close()
  }
}

/** ほかの端末の画面に出す、この端末の名前。 */
export function label() {
  const agent = navigator.userAgent
  const find = (names) => names.find(([pattern]) => pattern.test(agent))?.[1]
  // iPad は Mac と名乗る。
  const pad = /Macintosh/.test(agent) && navigator.maxTouchPoints > 1
  const machine = pad
    ? 'iPad'
    : find([
        [/iPhone/, 'iPhone'],
        [/iPad/, 'iPad'],
        [/Android/, 'Android'],
        [/Windows/, 'Windows'],
        [/Macintosh/, 'Mac'],
        [/CrOS/, 'Chromebook'],
        [/Linux/, 'Linux'],
      ])
  const browser = find([
    [/Edg/, 'Edge'],
    [/Firefox|FxiOS/, 'Firefox'],
    [/Chrome|CriOS/, 'Chrome'],
    [/Safari/, 'Safari'],
  ])
  return [machine, browser].filter(Boolean).join(' の ') || 'ブラウザ'
}

/** 文をファイルにして、ダウンロードさせる。 */
export function download(file, text) {
  // 先頭の印が無いと、iPhone などで開いたときに文字化けすることがある。
  const url = URL.createObjectURL(new Blob(['\ufeff', text], { type: 'text/plain;charset=utf-8' }))
  Object.assign(document.createElement('a'), { href: url, download: file }).click()
  setTimeout(() => URL.revokeObjectURL(url), 60_000)
}
