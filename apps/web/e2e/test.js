// Web 版をブラウザで動かして確かめる。先に apps/web/build.sh と cargo build -p fuminel-server を済ませる。
//
//   npm test -- chromium webkit
//
// cloud も付けると、ログインと同期も確かめる。先に ./services.sh で、試験用のサーバーを動かす。
//
//   npm test -- chromium webkit cloud
//
// 画面は1枚の絵なので、書いたものは端末に残した中身で確かめる。画面の写真は target/e2e/ に残す。

import assert from 'node:assert/strict'
import { spawn } from 'node:child_process'
import { mkdir, readFile } from 'node:fs/promises'
import { once } from 'node:events'
import { fileURLToPath } from 'node:url'
import * as playwright from 'playwright'
import * as cloud from './cloud.js'

const root = fileURLToPath(new URL('../../../', import.meta.url))
const shots = `${root}target/e2e/`
/** 描くのに GPU を使えない機械でも動かす。 */
const ARGS = {
  chromium: ['--use-angle=swiftshader', '--enable-unsafe-swiftshader', '--ignore-gpu-blocklist'],
}

const servers = []

/** サーバーを動かし、アドレスを返す。 */
async function serve(env = {}) {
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
async function ready(page) {
  await page.waitForFunction(() => !document.querySelector('#status'), null, { timeout: 60_000 })
  await page.waitForTimeout(1000)
}

/** 端末に残した中身に、`text` があるか。 */
function kept(page, text) {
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

async function until(what, check) {
  const end = Date.now() + 15_000
  while (!(await check())) {
    assert(Date.now() < end, `待っても、こうならない：${what}`)
    await new Promise((resolve) => setTimeout(resolve, 200))
  }
}

/** 空の本棚の「新しい作品を書く」を押す。 */
async function begin(page) {
  await page.mouse.click(676, 536)
  await page.waitForTimeout(1000)
}

/** 欄を押し、焦点が移ってから入力する。 */
async function type(page, x, y, text) {
  await page.mouse.click(x, y)
  await page.waitForTimeout(500)
  await page.keyboard.insertText(text)
}

/** Mac では Ctrl の代わりに ⌘ を押す。Playwright の WebKit は、どの OS の上でも Mac と名乗る。 */
async function shortcut(page, key) {
  const mac = await page.evaluate(() => navigator.userAgent.includes('Mac'))
  await page.keyboard.press(`${mac ? 'Meta' : 'Control'}+${key}`)
}

/** メールの番号でログインする。`nth` は、このアドレスでログインする回数。 */
async function logIn(page, address, nth) {
  await type(page, 550, 371, address)
  await page.keyboard.press('Enter')
  let code
  await until('番号が届く', async () => (code = await cloud.code(address, nth)))
  await page.waitForTimeout(1000)
  for (const digit of code) await page.keyboard.press(digit, { delay: 50 })
  await page.waitForTimeout(3000)
}

const tests = {
  async '書いたものが残り、元に戻せる'({ page, shot }) {
    await begin(page)
    await page.keyboard.insertText('吾輩は猫である。')
    await until('書いた文が残る', () => kept(page, '吾輩は猫である。'))
    await shot('written')
    await shortcut(page, 'z')
    await until('元に戻した文が残る', async () => !(await kept(page, '吾輩は猫である。')))
    await shortcut(page, 'Shift+z')
    await until('やり直した文が残る', () => kept(page, '吾輩は猫である。'))
    await page.reload()
    await ready(page)
    await shot('shelf')
    assert(await kept(page, '吾輩は猫である。'))
  },

  async 'ブラウザの「元に戻す」でも戻せる'({ page }) {
    await begin(page)
    await page.keyboard.insertText('ニャーニャー')
    await until('書いた文が残る', () => kept(page, 'ニャーニャー'))
    // キーを押さずに、編集メニューから選んだのと同じことをする。
    await page.evaluate(() => document.execCommand('undo'))
    await until('元に戻した文が残る', async () => !(await kept(page, 'ニャーニャー')))
    await page.evaluate(() => document.execCommand('insertText', false, 'と泣いた'))
    await until('続けて書いた文が残る', () => kept(page, 'と泣いた'))
  },

  async '縦書きでも書ける'({ page, shot }) {
    await begin(page)
    await shortcut(page, 'e')
    await page.waitForTimeout(500)
    await page.keyboard.insertText('名前はまだ無い。')
    await until('書いた文が残る', () => kept(page, '名前はまだ無い。'))
    await shot('vertical')
  },

  async 'つながっていなくても開ける'({ page, context, shot }) {
    await page.evaluate(() => navigator.serviceWorker.ready)
    await context.setOffline(true)
    await page.reload()
    await ready(page)
    await begin(page)
    await page.keyboard.insertText('どこで生れたか')
    await until('書いた文が残る', () => kept(page, 'どこで生れたか'))
    await shot('offline')
  },

  async '2つ目のタブに引き継げる'({ page, context, url, shot }) {
    await begin(page)
    await page.keyboard.insertText('とんと見当がつかぬ。')
    const second = await context.newPage()
    await second.goto(url)
    await second.click('button')
    await ready(second)
    assert(await kept(second, 'とんと見当がつかぬ。'))
    assert.match(await page.textContent('#status'), /ほかのタブで開きました/)
    await shot('taken', second)
  },
}

const cloudTests = {
  async 'アカウントを作り、2台で同期する'({ page, context, url, shot, open }) {
    const address = `${crypto.randomUUID()}@example.com`
    await logIn(page, address, 1)
    await shot('cloud-words')
    // 控えるまでは、次へ進めない。
    await page.mouse.click(683, 562)
    await page.waitForTimeout(300)
    await page.mouse.click(460, 464)
    await page.waitForFunction(() => globalThis.copied)
    const record = await page.evaluate(() => globalThis.copied)
    const downloading = page.waitForEvent('download')
    await page.mouse.click(640, 464)
    const file = await downloading
    assert.match(file.suggestedFilename(), /^Fuminel-復元コード-\d{4}-\d\d-\d\d\.txt$/)
    assert.equal(await readFile(await file.path(), 'utf8'), `\ufeff${record}`)
    const words = record.trim().split('\n').at(-1).split(' ')
    assert.equal(words.length, 24)
    await shot('cloud-saved')
    await page.mouse.click(683, 562)
    await page.waitForTimeout(500)
    for (const word of words.slice(0, 3)) {
      await page.keyboard.insertText(word)
      await page.waitForTimeout(100)
      await page.keyboard.press(word === words[2] ? 'Enter' : 'Tab')
      await page.waitForTimeout(100)
    }
    await page.waitForTimeout(2000)
    await begin(page)
    await page.keyboard.insertText('吾輩は猫である。')

    const other = await open()
    await logIn(other, address, 2)
    await other.mouse.click(550, 460)
    await other.waitForTimeout(500)
    await type(other, 550, 320, record)
    await other.keyboard.press('Enter')
    await until('書いた文が、2台目に届く', () => kept(other, '吾輩は猫である。'))
    await shot('cloud-shelf', other)

    await other.mouse.click(420, 140)
    await other.waitForTimeout(1500)
    await page.keyboard.insertText('名前はまだ無い。')
    await until('続きが、2台目に届く', () => kept(other, '名前はまだ無い。'))

    // つながっていない間に、同じ段落を別々に書く。
    await context.setOffline(true)
    await page.keyboard.insertText('どこで生れたか')
    await until('手元に残る', () => kept(page, 'どこで生れたか'))
    await type(other, 700, 300, 'ニャーニャー')
    await until('手元に残る', () => kept(other, 'ニャーニャー'))
    await context.setOffline(false)
    for (const one of [page, other]) {
      await until('どちらも残る', async () => {
        return (await kept(one, 'どこで生れたか')) && (await kept(one, 'ニャーニャー'))
      })
    }
    await shot('cloud-conflict')

    // 読み直しても、ログインし直さずに開ける。
    await page.reload()
    await ready(page)
    await shot('cloud-again')
    assert.equal(await page.evaluate(() => localStorage.getItem('fuminel.owner') !== null), true)
  },
}

const names = process.argv.slice(2)
const suites = [[await serve(), tests]]
let gateway
if (names.includes('cloud')) {
  gateway = await cloud.gateway()
  suites.push([await serve(cloud.env), cloudTests])
}
const cases = suites.flatMap(([url, tests]) => {
  return Object.entries(tests).map(([title, test]) => [url, title, test])
})

let failed = 0
await mkdir(shots, { recursive: true })
/** 1つのブラウザで、すべて確かめる。 */
async function run(name) {
  const browser = await playwright[name].launch({ args: ARGS[name] })
  for (const [url, title, test] of cases) {
    const errors = []
    const contexts = []
    /** 別の端末として開く。 */
    const open = async () => {
      const context = await browser.newContext({ viewport: { width: 1100, height: 700 } })
      contexts.push(context)
      context.on('weberror', (error) => errors.push(error.error().message))
      context.on('console', (message) => {
        if (message.type() === 'error' && /panicked/.test(message.text())) {
          errors.push(message.text())
        }
      })
      await context.addInitScript(cloud.reveal)
      const page = await context.newPage()
      await page.goto(url)
      await ready(page)
      return page
    }
    let page
    const shot = (at, of = page) => of.screenshot({ path: `${shots}${name}-${at}.png` })
    try {
      page = await open()
      await test({ page, context: page.context(), url, shot, open })
      assert.deepEqual(errors, [])
      console.log(`ok   ${name} ${title}`)
    } catch (error) {
      failed += 1
      console.log(`FAIL ${name} ${title}\n${error.stack}\n${errors.join('\n')}`)
      await shot(`failed-${failed}`).catch(() => {})
    }
    for (const context of contexts) await context.close()
  }
  await browser.close()
}
await Promise.all(names.filter((name) => name !== 'cloud').map(run))
for (const server of servers) server.kill()
gateway?.close()
process.exitCode = failed ? 1 : 0
