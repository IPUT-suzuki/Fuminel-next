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

/** 本棚の「続きから」の作品を開く。 */
async function resume(page) {
  await page.mouse.click(420, 140)
  await page.waitForTimeout(1500)
}

/** 執筆面に見えている本文。 */
async function shown(page) {
  await type(page, 700, 500, '')
  await page.evaluate(() => (globalThis.copied = ''))
  await shortcut(page, 'a')
  await shortcut(page, 'c')
  await page.waitForTimeout(200)
  return page.evaluate(() => globalThis.copied)
}

/** Mac では Ctrl の代わりに ⌘ を押す。Playwright の WebKit は、どの OS の上でも Mac と名乗る。 */
async function shortcut(page, key) {
  const mac = await page.evaluate(() => navigator.userAgent.includes('Mac'))
  await page.keyboard.press(`${mac ? 'Meta' : 'Control'}+${key}`)
}

/** メールの番号でログインする。`nth` は、このアドレスでログインする回数。 */
async function logIn(page, address, nth) {
  await type(page, 550, 445, address)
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

  async '書いてすぐに閉じても残る'({ page, context, url }) {
    await begin(page)
    await page.keyboard.insertText('森の家')
    await until('書いた文が残る', () => kept(page, '森の家'))
    // 控えに残っていれば、開き直したときに端末の中身に入る。
    const leave = {
      読み直す: async (page) => (await page.reload(), page),
      別のページに移る: async (page) => {
        await page.goto('about:blank')
        await page.goto(url)
        return page
      },
      タブを閉じる: async (page) => {
        const other = await context.newPage()
        await page.close({ runBeforeUnload: false })
        await other.goto(url)
        return other
      },
    }
    for (const [how, go] of Object.entries(leave)) {
      await page.waitForTimeout(1000)
      await page.keyboard.insertText(how)
      await page.waitForTimeout(100)
      page = await go(page)
      await ready(page)
      await resume(page)
      await until(`${how}直前に書いた文が残る`, () => kept(page, how))
      const text = await shown(page)
      assert.equal(text.split(how).length, 2, text)
      await until('控えが消える', () => page.evaluate(() => !Object.keys(localStorage).some((name) => name.includes('draft'))))
      await page.keyboard.press('End')
    }
  },

  async '端末との接続が切れても残せる'({ page }) {
    await begin(page)
    await page.keyboard.insertText('森の家')
    await until('書いた文が残る', () => kept(page, '森の家'))
    // 形を変えようとするタブがあると、開いていた接続は閉じる。
    await page.evaluate(async () => {
      const request = indexedDB.open('fuminel', 2)
      await new Promise((resolve) => {
        request.onupgradeneeded = () => request.transaction.abort()
        request.onerror = resolve
      })
    })
    await page.keyboard.insertText('帰り道')
    await until('続けて書いた文が残る', () => kept(page, '帰り道'))
  },

  async '2つのタブで同時に鍵を残せる'({ page, context, url }) {
    const other = await context.newPage()
    await other.goto(url)
    const keep = (page, name) => {
      return page.evaluate(async (name) => {
        const main = document.querySelector('script[src*="main.js"]').src
        const { Keys } = await import(new URL('./keys.js', main))
        const keys = new Keys()
        await keys.keep(name, new Uint8Array([1, 2, 3]))
        return (await keys.all()).map(([name]) => name)
      }, name)
    }
    for (let time = 0; time < 5; time++) {
      await page.evaluate(() => new Promise((resolve) => (indexedDB.deleteDatabase('fuminel-keys').onsuccess = resolve)))
      await Promise.all([keep(page, 'one'), keep(other, 'two')])
      assert.deepEqual((await keep(page, 'three')).sort(), ['one', 'three', 'two'])
    }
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

  async '2つのタブで一緒に書ける'({ page, context, url, shot }) {
    await begin(page)
    await page.keyboard.insertText('とんと見当がつかぬ。')
    await until('書いた文が残る', () => kept(page, 'とんと見当がつかぬ。'))
    const second = await context.newPage()
    await second.goto(url)
    await ready(second)
    await resume(second)
    await page.keyboard.insertText('薄暗いじめじめした所で')
    await until('ほかのタブに出る', async () => (await shown(second)).includes('薄暗いじめじめした所で'))
    await type(second, 700, 500, 'ニャーニャー')
    await until('元のタブに出る', async () => (await shown(page)).includes('ニャーニャー'))
    await shot('tabs', second)

    // 同じ段落に、同時に書く。
    await type(page, 700, 500, '')
    await type(second, 700, 500, '')
    await Promise.all([page.keyboard.insertText('泣いていた'), second.keyboard.insertText('記憶している')])
    await until('どちらも残る', async () => {
      return (await kept(page, '泣いていた')) && (await kept(page, '記憶している'))
    })

    // 片方を閉じても、もう片方で続けられる。
    await second.keyboard.insertText('吾輩はここで')
    await until('閉じるタブで書いた文が残る', () => kept(page, '吾輩はここで'))
    await shot('tabs-conflict', second)
    await second.close()
    await type(page, 700, 500, '始めて人間')
    await until('続けて書いた文が残る', () => kept(page, '始めて人間'))
    assert(await kept(page, '吾輩はここで'))
  },
}

/** Chromium でだけ動かせるもの。 */
const chromiumTests = {
  async '変換している間に、ほかのタブが書いた文が残る'({ page, context, url }) {
    await begin(page)
    await page.keyboard.insertText('海')
    await until('書いた文が残る', () => kept(page, '海'))
    const second = await context.newPage()
    await second.goto(url)
    await ready(second)
    await resume(second)
    await type(second, 700, 500, '')
    await second.keyboard.press('End')
    const input = await context.newCDPSession(second)
    await input.send('Input.imeSetComposition', { text: '赤色', selectionStart: 2, selectionEnd: 2 })
    await second.waitForTimeout(200)
    await page.keyboard.insertText('青色')
    await until('変換の間に書いた文が残る', () => kept(page, '青色'))
    await second.waitForTimeout(500)
    await input.send('Input.insertText', { text: '赤色' })
    await until('変換した文が残る', () => kept(second, '赤色'))
    await second.waitForTimeout(700)
    assert(await kept(second, '青色'))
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
    // 24語で加わったことが、1台目に出る。自分の端末だと答える。
    await shot('cloud-joined')
    await page.mouse.click(832, 561)
    await until('端末を覚える', () => page.evaluate(() => {
      const known = Object.keys(localStorage).find((name) => name.startsWith('fuminel.devices-'))
      return localStorage.getItem(known).split(' ').length === 2
    }))
    await type(page, 700, 300, '')
    await page.keyboard.press('End')

    await resume(other)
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

    // 2つ目のタブもログインし直さずに開け、どちらで書いても、もう1台に届く。
    const second = await context.newPage()
    await second.goto(url)
    await ready(second)
    await resume(second)
    await type(second, 700, 500, '薄暗い')
    await until('2つ目のタブで書いた文が、2台目に届く', () => kept(other, '薄暗い'))
    await resume(page)
    await type(page, 700, 500, 'じめじめした')
    await until('1つ目のタブで書いた文が、2台目に届く', () => kept(other, 'じめじめした'))
    await until('2つ目のタブにも出る', async () => (await shown(second)).includes('じめじめした'))
    // ぶつかった段落は端末ごとに違うものが見えるので、新しい段落に書く。
    await type(other, 700, 500, '')
    await other.keyboard.press('Enter')
    await other.keyboard.insertText('人間というもの')
    for (const one of [page, second]) {
      await until('2台目で書いた文が、どちらのタブにも届く', async () => {
        return (await shown(one)).includes('人間というもの')
      })
    }
    await shot('cloud-tabs', second)
  },

  async 'ログアウトするときに、送り終えた作品だけを端末から消せる'({ open, shot }) {
    for (const sent of [true, false]) {
      const page = await open()
      await logIn(page, `${crypto.randomUUID()}@example.com`, 1)
      await page.mouse.click(460, 464)
      await page.waitForFunction(() => globalThis.copied)
      const record = await page.evaluate(() => globalThis.copied)
      await page.waitForTimeout(500)
      await page.mouse.click(683, 562)
      await page.waitForTimeout(500)
      const words = record.trim().split('\n').at(-1).split(' ')
      for (const at of [0, 1, 2]) {
        await page.keyboard.insertText(words[at])
        await page.waitForTimeout(100)
        await page.keyboard.press(at === 2 ? 'Enter' : 'Tab')
        await page.waitForTimeout(100)
      }
      await page.waitForTimeout(2000)
      await begin(page)
      await page.keyboard.insertText('吾輩は猫である。')
      await until('書いた文が残る', () => kept(page, '吾輩は猫である。'))

      await shortcut(page, ',')
      await page.waitForTimeout(500)
      await page.mouse.move(700, 400)
      await page.mouse.wheel(0, 3000)
      await page.waitForTimeout(500)
      await page.mouse.click(998, 555)
      // 窓を開くと、すぐに送り始める。送り終えるまでは選べない。
      await page.waitForTimeout(5000)
      await page.mouse.click(349, 253)
      await type(page, 550, 360, record)
      if (!sent) await page.evaluate(unsend)
      await shot(`cloud-sign-out-${sent}`, page)
      await page.mouse.click(716, 483)
      await until('鍵が消える', () => page.evaluate(signedOut))
      await page.waitForTimeout(3000)
      await shot(`cloud-signed-out-${sent}`, page)
      assert.equal(await kept(page, '吾輩は猫である。'), !sent)
    }
  },
}

/** 送っていない文があると、端末の記録に書く。画面には伝えない。 */
async function unsend() {
  const done = (request) => new Promise((resolve) => (request.onsuccess = () => resolve(request.result)))
  const base = await done(indexedDB.open('fuminel'))
  const store = base.transaction('parts', 'readwrite').objectStore('parts')
  const name = (await done(store.getAllKeys())).find((name) => name.startsWith('synced/work-'))
  const note = await done(store.get(name))
  note[8] = 1
  await done(store.put(note, name))
  base.close()
}

/** 端末に、アカウントの鍵が無い。 */
async function signedOut() {
  const done = (request) => new Promise((resolve) => (request.onsuccess = () => resolve(request.result)))
  const base = await done(indexedDB.open('fuminel-keys'))
  const names = await done(base.transaction('keys').objectStore('keys').getAllKeys())
  base.close()
  return !names.some((name) => name.startsWith('identity-'))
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
const chromiumCases = Object.entries(chromiumTests).map(([title, test]) => [suites[0][0], title, test])

let failed = 0
await mkdir(shots, { recursive: true })
/** 1つのブラウザで、すべて確かめる。 */
async function run(name) {
  const browser = await playwright[name].launch({ args: ARGS[name] })
  for (const [url, title, test] of name === 'chromium' ? [...cases, ...chromiumCases] : cases) {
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
