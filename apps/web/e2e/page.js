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
