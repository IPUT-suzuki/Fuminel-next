// ブラウザの試験（test.js）と、画面の写真（screens.js）の両方で使うもの。

import assert from 'node:assert/strict'
import { spawn } from 'node:child_process'
import { once } from 'node:events'
import { fileURLToPath } from 'node:url'
import * as cloud from './cloud.js'

export const root = fileURLToPath(new URL('../../../', import.meta.url))
/** 描くのに GPU を使えない機械でも動かす。 */
export const ARGS = {
  chromium: ['--use-angle=swiftshader', '--enable-unsafe-swiftshader', '--ignore-gpu-blocklist'],
}

export const servers = []
// 途中で落ちても、動かしたサーバーを残さない。
process.on('exit', () => servers.forEach((server) => server.kill()))

/** サーバーを動かし、アドレスを返す。 */
export async function serve(env = {}) {
  const server = spawn(process.env.FUMINEL_SERVER ?? `${root}target/debug/fuminel-server`, {
    cwd: root,
    env: { ...process.env, FUMINEL_ADDR: '127.0.0.1:0', ...env },
    stdio: ['ignore', 'pipe', 'inherit'],
  })
  servers.push(server)
  const [line] = await once(server.stdout, 'data')
  return line.toString().trim()
}

/** 開いて、作品を1つ作れる所まで待つ。 */
export async function ready(page) {
  await page.waitForFunction(() => !document.querySelector('#status'), null, { timeout: 60_000 })
  await page.waitForTimeout(1000)
}

/** 端末に残した中身に、`text` があるか。 */
export function kept(page, text) {
  return page.evaluate(async (text) => {
    const done = (request) =>
      new Promise((resolve, reject) => {
        request.onsuccess = () => resolve(request.result)
        request.onerror = () => reject(request.error)
      })
    const base = await done(indexedDB.open('fuminel'))
    const values = await done(base.transaction('parts').objectStore('parts').getAll())
    base.close()
    return values.some((value) => value instanceof Uint8Array && new TextDecoder().decode(value).includes(text))
  }, text)
}

export async function until(what, check) {
  const end = Date.now() + 15_000
  while (!(await check())) {
    assert(Date.now() < end, `待っても、こうならない：${what}`)
    await new Promise((resolve) => setTimeout(resolve, 200))
  }
}

/** 空の本棚の「新しい作品を書く」を押す。 */
export async function begin(page) {
  await page.mouse.click(676, 536)
  await page.waitForTimeout(1000)
}

/** 欄を押し、焦点が移ってから入力する。 */
export async function type(page, x, y, text) {
  await page.mouse.click(x, y)
  await page.waitForTimeout(500)
  await page.keyboard.insertText(text)
}

/** Mac では Ctrl の代わりに ⌘ を押す。Playwright の WebKit は、どの OS の上でも Mac と名乗る。 */
export async function shortcut(page, key) {
  const mac = await page.evaluate(() => navigator.userAgent.includes('Mac'))
  await page.keyboard.press(`${mac ? 'Meta' : 'Control'}+${key}`)
}

/** ブラウザのメニューから貼り付けたのと同じことをする。 */
function paste(page, text) {
  return page.evaluate((text) => {
    const clipboardData = new DataTransfer()
    clipboardData.setData('text/plain', text)
    document.activeElement.dispatchEvent(new ClipboardEvent('paste', { clipboardData, bubbles: true, cancelable: true }))
  }, text)
}

/** メールの番号でログインする。`nth` は、このアドレスでログインする回数。2回目からは、番号を貼り付ける。 */
export async function logIn(page, address, nth) {
  // 欄の字の所でなく、枠の左端のアイコンを押す。
  await type(page, 395, 445, address)
  await page.keyboard.press('Enter')
  let code
  await until('番号が届く', async () => (code = await cloud.code(address, nth)))
  await page.waitForTimeout(1000)
  if (nth > 1) await paste(page, code)
  else for (const digit of code) await page.keyboard.press(digit, { delay: 50 })
  await page.keyboard.press('Enter')
  await page.waitForTimeout(3000)
}

/** 横長の見本。通常の資料では空枠を置いてからファイルを選べる。 */
export async function insertHarbor(page) {
  await begin(page)
  await page.mouse.click(19, 97)
  await page.waitForTimeout(500)
  await type(page, 238, 98, '灯台')
  const key = async (name) => {
    await page.keyboard.press(name)
    await page.waitForTimeout(200)
  }
  await key('Enter')
  await page.keyboard.insertText('/')
  for (let i = 0; i < 4; i++) await key('ArrowDown')
  await key('ArrowRight')
  await key('ArrowDown')
  await key('ArrowDown')
  let opened = 0
  page.on('filechooser', () => opened++)
  await key('Enter')
  await until('選択前の空枠を保存', () => kept(page, '!() '))
  assert.equal(opened, 0)
  await fillHarbor(page, 654, 129)
  await until('画像の番号と実寸を保存', () => kept(page, '-960x480)'))
  await page.waitForTimeout(600)
  assert.equal(opened, 1)
}

/** 中央に置かれた画像の右端を内側に90px動かす。 */
export async function resizeHarbor(page) {
  await page.mouse.move(937, 200)
  await page.mouse.down()
  await page.mouse.move(847, 200, { steps: 10 })
  await page.mouse.up()
  await until('縦横比を保って本文幅の50%で保存', () => kept(page, '-960x480#p50)'))
}

/** 本文幅の半分にした写真の右上から、切り抜きを開く。 */
export async function openCrop(page) {
  await page.mouse.move(823, 105)
  await page.waitForTimeout(300)
  await page.mouse.click(823, 105, { delay: 100 })
  await page.waitForTimeout(500)
}

/** 正方形の左上を縮めてから、枠を灯台の方へ移す。 */
export async function cropHarbor(page) {
  await openCrop(page)
  await page.mouse.click(262, 559)
  await page.waitForTimeout(400)
  for (const [x, y, dx, dy] of [[375, 175, 35, 35], [550, 340, -70, 0]]) {
    await page.mouse.move(x, y)
    await page.mouse.down()
    await page.mouse.move(x + dx, y + dy, { steps: 10 })
    await page.mouse.up()
    await page.waitForTimeout(300)
  }
}

/** 用意した画像枠に、実際のファイル選択を通して横長の見本を入れる。 */
export async function fillHarbor(page, x, y) {
  await page.mouse.move(x, y)
  await page.waitForTimeout(500)
  const png = await page.evaluate(() => {
    const canvas = Object.assign(document.createElement('canvas'), { width: 960, height: 480 })
    const pen = canvas.getContext('2d')
    const sky = pen.createLinearGradient(0, 0, 0, 480)
    sky.addColorStop(0, '#7baabc')
    sky.addColorStop(0.56, '#ffdcad')
    sky.addColorStop(0.57, '#819fa7')
    sky.addColorStop(1, '#325973')
    pen.fillStyle = sky
    pen.fillRect(0, 0, 960, 480)
    pen.fillStyle = '#fff5d4'
    pen.beginPath()
    pen.arc(580, 200, 63, 0, 2 * Math.PI)
    pen.fill()
    for (let i = 0; i < 27; i++) {
      const w = 55 + 50 * Math.sin(i * 13)
      pen.fillRect(585 - w / 2 + 14 * Math.sin(i), 280 + i * 6, w, 2)
    }
    pen.fillStyle = '#617788'
    pen.fill(new Path2D('M0 150L80 124L180 192L220 170L440 272H0Z M650 272L830 138L885 156L960 108V272Z'))
    pen.fillStyle = '#274359'
    pen.fill(new Path2D('M0 164L170 249L295 265L440 319H0Z M960 177L860 268L751 298L668 338H960Z'))
    pen.fillStyle = '#fff0d6'
    pen.fill(new Path2D('M301 275L314 128H345L358 284Z'))
    pen.fillStyle = '#b6543f'
    pen.fill(new Path2D('M301 130L330 103L359 130Z M310 165H349L352 198H307Z'))
    pen.fillStyle = '#233749'
    pen.fill(new Path2D('M310 130H349V157H310Z M0 244L185 290L292 261L397 285L495 365H0Z M960 252L872 340L746 366L630 480H960Z'))
    pen.fillStyle = '#ffda91'
    pen.fillRect(318, 134, 23, 19)
    return canvas.toDataURL().split(',')[1]
  })
  const [chooser] = await Promise.all([
    page.waitForEvent('filechooser', { timeout: 8000 }),
    page.mouse.click(x, y, { delay: 100 }),
  ])
  await chooser.setFiles({ name: 'harbor.png', mimeType: 'image/png', buffer: Buffer.from(png, 'base64') })
}
