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

/** 画像の置き場に上げ、返事の番号を返す。 */
export async function put(url, body) {
  const headers = { 'content-type': 'application/octet-stream' }
  return (await fetch(url, { method: 'PUT', headers, body })).status
}

/** 画像の置き場から下ろし、返事の番号と中身を返す。 */
export async function get(url) {
  const response = await fetch(url, { cache: 'no-store' })
  return [response.status, new Uint8Array(await response.arrayBuffer())]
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

/** 題、番号を付けた語、文を1枚の紙にして、印刷の画面を開く。紙の形は index.html の `#paper`。 */
export function print(title, words, text) {
  const paper = Object.assign(document.createElement('article'), { id: 'paper' })
  const add = (parent, tag, textContent = '') =>
    parent.appendChild(Object.assign(document.createElement(tag), { textContent }))
  add(paper, 'h1', title)
  const list = add(paper, 'ol')
  for (const word of words) add(list, 'li', word)
  add(paper, 'pre', text)
  // 印刷の画面が開いている間は、ここで止まる。Rust から呼ばれている途中で止めないように、返してから開く。
  setTimeout(() => {
    document.querySelector('#paper')?.remove()
    document.body.append(paper)
    addEventListener('afterprint', () => paper.remove(), { once: true })
    window.print()
  })
}
