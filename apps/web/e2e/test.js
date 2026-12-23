// Web 版をブラウザで動かして確かめる。先に apps/web/build.sh と cargo build -p fuminel-server を済ませる。
//
//   npm test -- chromium webkit
//
// 画面は1枚の絵なので、書いたものは端末に残した中身で確かめる。画面の写真は target/e2e/ に残す。

import assert from 'node:assert/strict'
import { spawn } from 'node:child_process'
import { mkdir } from 'node:fs/promises'
import { once } from 'node:events'
import { fileURLToPath } from 'node:url'
import * as playwright from 'playwright'

const root = fileURLToPath(new URL('../../../', import.meta.url))
const shots = `${root}target/e2e/`
/** 描くのに GPU を使えない機械でも動かす。 */
const ARGS = {
  chromium: ['--use-angle=swiftshader', '--enable-unsafe-swiftshader', '--ignore-gpu-blocklist'],
}

const server = spawn(process.env.FUMINEL_SERVER ?? `${root}target/debug/fuminel-server`, {
  cwd: root,
  env: { ...process.env, FUMINEL_ADDR: '127.0.0.1:0' },
  stdio: ['ignore', 'pipe', 'inherit'],
})
const [line] = await once(server.stdout, 'data')
const url = line.toString().trim()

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
    return values.some((value) => new TextDecoder().decode(value).includes(text))
  }, text)
}

async function until(what, check) {
  const end = Date.now() + 10_000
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

/** Mac では Ctrl の代わりに ⌘ を押す。Playwright の WebKit は、どの OS の上でも Mac と名乗る。 */
async function shortcut(page, key) {
  const mac = await page.evaluate(() => navigator.userAgent.includes('Mac'))
  await page.keyboard.press(`${mac ? 'Meta' : 'Control'}+${key}`)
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

  async '2つ目のタブに引き継げる'({ page, context, shot }) {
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

let failed = 0
await mkdir(shots, { recursive: true })
for (const name of process.argv.slice(2)) {
  const browser = await playwright[name].launch({ args: ARGS[name] })
  for (const [title, test] of Object.entries(tests)) {
    const context = await browser.newContext({ viewport: { width: 1100, height: 700 } })
    const page = await context.newPage()
    const errors = []
    context.on('weberror', (error) => errors.push(error.error().message))
    context.on('console', (message) => {
      if (message.type() === 'error' && /panicked/.test(message.text())) errors.push(message.text())
    })
    const shot = (at, of = page) => of.screenshot({ path: `${shots}${name}-${at}.png` })
    try {
      await page.goto(url)
      await ready(page)
      await test({ page, context, shot })
      assert.deepEqual(errors, [])
      console.log(`ok   ${name} ${title}`)
    } catch (error) {
      failed += 1
      console.log(`FAIL ${name} ${title}\n${error.stack}\n${errors.join('\n')}`)
      await shot(`failed-${failed}`).catch(() => {})
    }
    await context.close()
  }
  await browser.close()
}
server.kill()
process.exitCode = failed ? 1 : 0
