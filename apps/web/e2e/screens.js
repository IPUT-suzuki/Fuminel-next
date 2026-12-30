// docs/screens.md に載せる、すべての画面の写真を docs/screens/ に撮る。
//
//   ./services.sh down && ./services.sh   # login・account・notice を撮るときだけ。空のサーバーから始める
//   npm run screens                       # 全部
//   npm run screens -- desk shelf-delete   # 名前がこれで始まるものだけ
//   npm run screens -- desk-sticky.png     # この1枚だけ
//
// 先に apps/web/build.sh と cargo build -p fuminel-server を済ませる。
// 画面は1枚の絵なので、窓の大きさを 1100×700 に決め、押す所は座標で書く。部品を動かしたら、ここも直す。

import assert from 'node:assert/strict'
import { mkdir } from 'node:fs/promises'
import jsqr from 'jsqr'
import { chromium } from 'playwright'
import * as cloud from './cloud.js'
import { ARGS, begin, kept, logIn, ready, root, serve, servers, shortcut, type, until } from './page.js'

const folder = `${root}docs/screens/`
const wanted = process.argv.slice(2)
const wants = (name) =>
  !wanted.length || wanted.some((start) => (start.endsWith('.png') ? start === `${name}.png` : name.startsWith(start)))
const pause = (ms) => new Promise((resolve) => setTimeout(resolve, ms))

const errors = []
const devices = []

/**
 * 新しい端末として、窓を用意する。`fixed` なら、いつ撮っても同じ日時から始める。
 * 1つのブラウザは1か所で描くので、並べて進めても遅れないように、端末ごとにブラウザを分ける。
 */
async function device({ fixed = true, ...options } = {}) {
  const browser = await chromium.launch({ args: ARGS.chromium })
  const context = await browser.newContext({
    viewport: { width: 1100, height: 700 },
    locale: 'ja-JP',
    timezoneId: 'Asia/Tokyo',
    ...options,
  })
  context.on('console', (message) => {
    if (/panicked/.test(message.text())) errors.push(message.text())
  })
  await context.addInitScript(cloud.reveal)
  const page = await context.newPage()
  devices.push(page)
  if (fixed) await page.clock.install({ time: new Date('2026-04-15T10:00:00+09:00') })
  return page
}

async function open(url, options) {
  const page = await device(options)
  await page.goto(url)
  await ready(page)
  return page
}

/** `at` を押して、動きが止まるのを待つ。 */
async function press(page, at, options) {
  await page.mouse.click(...at, options)
  await pause(800)
}

/** ポインターを空いた所へよけ、`name` の写真を残す。 */
async function shoot(page, name, away = [1000, 640]) {
  if (!wants(name)) return
  if (away) await page.mouse.move(...away)
  await pause(700)
  await page.screenshot({ path: `${folder}${name}.png` })
}

async function escape(page) {
  await page.keyboard.press('Escape')
  await pause(600)
}

const RAIL = {
  desk: [19, 58],
  materials: [19, 97],
  versions: [19, 137],
  sticky: [19, 177],
  notices: [19, 577],
  shelf: [19, 618],
  settings: [19, 657],
}
const ADD = { folder: [210, 98], material: [238, 98] }
/** いちばん下に浮かんだお知らせの、ボタン。 */
const NOTICE = [130, 632]
const SETTINGS = { account: [120, 124], plugins: [120, 158], display: [110, 224], shortcuts: [110, 258] }
/** 端末が2台あるときに、設定の「アカウント」を下まで送った所の、行のボタン。 */
const ACCOUNT = {
  remove: [1017, 225],
  check: [1003, 390],
  renew: [1003, 451],
  'sign-out': [999, 553],
  delete: [1017, 616],
}

/** 1作品を書いて、題と本文がある状態にする。 */
async function write(page) {
  const text = '　朝の港には、だれもいなかった。'
  await begin(page)
  await page.keyboard.insertText(text)
  await until('書いた文が残る', () => kept(page, text))
}

const scenes = {
  async entry(url) {
    const wasm = '**/fuminel_web_bg.wasm'
    const waiting = await device()
    await waiting.route(wasm, () => {})
    await waiting.goto(url, { waitUntil: 'commit' })
    // 待たせている印は、少し遅れて出て、行を書いていく。書き終えた所を撮る。
    await pause(2300)
    await shoot(waiting, 'entry-loading')

    const failed = await device()
    await failed.route(wasm, (route) => route.abort())
    await failed.goto(url)
    await failed.waitForSelector('#status.failed')
    await shoot(failed, 'entry-failed')

    const unread = await device()
    await unread.route('**/main.js', (route) => route.abort())
    await unread.goto(url)
    await unread.waitForSelector('#again')
    await shoot(unread, 'entry-unread')

    const stopped = await open(url)
    await stopped.evaluate(() => {
      dispatchEvent(new CustomEvent('gpuigraphicslost', { cancelable: true, detail: { phase: 'draw' } }))
    })
    await shoot(stopped, 'entry-stopped')
  },

  async shelf(url) {
    const page = await open(url)
    await shoot(page, 'shelf-empty')
    await write(page)
    await shortcut(page, 'o')
    await pause(900)
    await shoot(page, 'shelf-works')
    await press(page, [700, 500], { button: 'right' })
    await shoot(page, 'shelf-work-menu', null)
    await escape(page)
    await press(page, [602, 313])
    await shoot(page, 'shelf-sort-menu', null)
    await escape(page)
    await press(page, [537, 313])
    await shoot(page, 'shelf-list')
    await press(page, [700, 428], { button: 'right' })
    await press(page, [735, 517])
    await shoot(page, 'shelf-delete')
  },

  async settings(url) {
    const page = await open(url)
    await press(page, RAIL.settings)
    for (const name of ['plugins', 'display', 'shortcuts']) {
      await press(page, SETTINGS[name])
      await shoot(page, `settings-${name}`, [700, 690])
    }
  },

  async desk(url) {
    const page = await open(url)
    await write(page)
    await shoot(page, 'desk-text')
    await shoot(page, 'desk-rail', RAIL.materials)
    await shortcut(page, 'e')
    await shoot(page, 'desk-vertical')
    await shortcut(page, 'e')
    await press(page, [237, 137])
    await shoot(page, 'desk-chapter-menu', null)
    await escape(page)
    await press(page, [150, 171], { button: 'right' })
    await shoot(page, 'desk-episode-menu', null)
    await escape(page)
    await press(page, [325, 17], { button: 'right' })
    await shoot(page, 'desk-tab-menu', null)
    await escape(page)
    await press(page, [1074, 17])
    await shoot(page, 'desk-right')
    await shortcut(page, 'Shift+b')

    // 付箋は、プラグインをオンにすると出る。
    await press(page, RAIL.settings)
    await press(page, SETTINGS.plugins)
    await press(page, [641, 174])
    await press(page, RAIL.desk)
    await page.mouse.move(1092, 500)
    await pause(700)
    await page.mouse.move(1080, 505)
    await page.mouse.down()
    await page.mouse.move(850, 300, { steps: 15 })
    await page.mouse.up()
    await pause(900)
    await page.keyboard.insertText('灯台の名前を決める')
    await shoot(page, 'desk-sticky')
    await press(page, RAIL.sticky)
    await shoot(page, 'desk-sticky-list')
    await press(page, RAIL.desk)

    await press(page, [500, 95])
    await shortcut(page, 'Enter')
    await pause(700)
    await page.keyboard.insertText('　二日目、船は来なかった。')
    await shortcut(page, '\\')
    await shoot(page, 'desk-split')

    await press(page, [1001, 301])
    await shoot(page, 'desk-sticky-removed')
    await press(page, RAIL.notices)
    await shoot(page, 'desk-sticky-restore')

    // 話の隣に、フォルダに入れた資料を開く。
    await press(page, RAIL.materials)
    await press(page, ADD.folder)
    await page.keyboard.insertText('人物')
    await page.keyboard.press('Enter')
    await pause(700)
    await press(page, [150, 138], { button: 'right' })
    await press(page, [215, 196])
    await press(page, [375, 295])
    await page.keyboard.insertText('ハル')
    await page.keyboard.press('Enter')
    await pause(700)
    await page.keyboard.insertText('港町の灯台守。十七歳。')
    await page.keyboard.press('Enter')
    await page.keyboard.insertText('左利き。')
    await pause(700)
    await shoot(page, 'desk-materials')
    await press(page, [150, 172], { button: 'right' })
    await page.mouse.move(200, 261)
    await shoot(page, 'desk-material-menu', null)
    await escape(page)
    await escape(page)
    await press(page, RAIL.versions)
    await press(page, [150, 62])
    await press(page, RAIL.desk)
    await press(page, [150, 205], { button: 'right' })
    await press(page, [215, 363])
    await shoot(page, 'desk-delete')
    await press(page, [703, 400])
    await shoot(page, 'desk-deleted')
    await press(page, RAIL.versions)
    await press(page, [100, 124])
    await shoot(page, 'desk-versions')
    await press(page, [130, 216])
    await shoot(page, 'desk-version-read')
    await press(page, [1000, 36])
    await shoot(page, 'desk-version-restore')
    await escape(page)
    await press(page, [100, 124], { button: 'right' })
    await shoot(page, 'desk-version-menu', null)
    await press(page, [150, 185])
    await shoot(page, 'desk-version-delete')
  },

  async starter(url) {
    const page = await open(url)
    await write(page)
    await press(page, RAIL.materials)
    await press(page, ADD.material)
    await shoot(page, 'starter-new')
    await press(page, [290, 182])
    await page.keyboard.insertText('ハル')
    await page.keyboard.press('Enter')
    await pause(700)
    await shoot(page, 'starter-page')
    if (wants('starter-width')) {
      await press(page, [662, 93])
      await shoot(page, 'starter-width')
      await escape(page)
      await press(page, [528, 125])
    }
    for (const value of ['ハル', 'ハルちゃん', '主人公', '十七歳', '灯台守', '穏やか', '港町で育った', '幼なじみがいる']) {
      await page.keyboard.insertText(value)
      await page.keyboard.press('Tab')
    }
    await page.keyboard.insertText('次の章で再会する。')
    await page.keyboard.press('Enter')
    await page.keyboard.insertText('/')
    await page.keyboard.insertText('箇条書き')
    await page.keyboard.press('Enter')
    await page.keyboard.insertText('古い手紙')
    await pause(500)
    await page.mouse.move(970, 500)
    await page.mouse.wheel(0, -600)
    await shoot(page, 'starter-notes')
    await press(page, [230, 184])
    await shoot(page, 'starter-template')
  },

  async profile(url) {
    const page = await open(url)
    await write(page)
    await press(page, RAIL.materials)
    await press(page, ADD.material)
    await press(page, [290, 214])
    await page.keyboard.insertText('潮見岬')
    await page.keyboard.press('Enter')
    await pause(700)
    for (const value of ['潮見岬', '北の入り江', '明治末期', '灯台守とその家族', '赤い縞の灯台', '日が沈むと、沖の船が一斉に明かりをともす。', 'かつての難所に、島で最初の灯台が建てられた。']) {
      await page.keyboard.insertText(value)
      await page.keyboard.press('Tab')
    }
    await page.mouse.move(940, 480)
    await page.mouse.wheel(0, -800)
    await pause(700)
    const art = await page.context().newPage()
    await art.goto(new URL('./harbor.svg', import.meta.url).href)
    const buffer = await art.locator('svg').screenshot()
    await art.close()
    const chooser = page.waitForEvent('filechooser', { timeout: 5000 })
    await press(page, [395, 140])
    await (await chooser).setFiles({ name: '潮見岬.png', mimeType: 'image/png', buffer })
    await until('岬の絵を入れる', () => kept(page, '-420x370)'))
    await shoot(page, 'profile-edit')
    await press(page, [984, 56])
    await shoot(page, 'profile-preview')
    await press(page, [1050, 56])
    await shoot(page, 'profile-md')
    await press(page, [984, 56])
    await page.setViewportSize({ width: 390, height: 844 })
    await pause(800)
    await press(page, [120, 138])
    await shoot(page, 'profile-small')
  },

  async heading(url) {
    const page = await open(url)
    await write(page)
    await press(page, RAIL.materials)
    await press(page, ADD.material)
    await press(page, [280, 118])
    await page.keyboard.insertText('ハル')
    await page.keyboard.press('Enter')
    await pause(700)
    await page.keyboard.insertText('性格')
    await page.keyboard.press('Shift+Home')
    await shoot(page, 'heading-select')
    await press(page, [500, 128])
    await shoot(page, 'heading-size')
  },

  async parts(url) {
    const page = await open(url)
    await write(page)
    await press(page, RAIL.materials)
    await press(page, ADD.material)
    await press(page, [280, 118])
    await page.keyboard.insertText('ハル')
    await page.keyboard.press('Enter')
    await pause(700)
    const add = async (x, y, offset) => {
      await press(page, [x, y])
      if (offset >= 124) await press(page, [x + 60, y + 124]) // もっと見る
      await press(page, [x + 60, y + offset])
    }
    await press(page, [283, 90])
    await shoot(page, 'parts-add', null)
    if (wants('parts-more')) {
      await press(page, [340, 214])
      await shoot(page, 'parts-more')
    }
    await press(page, [340, 154])
    await page.keyboard.insertText('立ち絵')
    await add(283, 95, 124)
    await page.keyboard.insertText('年齢')
    await page.keyboard.press('Enter')
    await page.keyboard.insertText('十七歳')
    await pause(500)
    await page.mouse.move(479, 241)
    await page.mouse.down()
    await page.mouse.move(1018, 147, { steps: 12 })
    await shoot(page, 'parts-drag', null)
    await page.mouse.up()
    await pause(650)
    for (const [y, name, value] of [[90, '仕事', '灯台守'], [119, '出身', '港町'], [148, '利き手', '左']]) {
      await add(673, y, 124)
      await page.keyboard.insertText(name)
      await page.keyboard.press('Enter')
      await page.keyboard.insertText(value)
    }
    await add(673, 176, 154) // 段組みの下に追加
    await add(283, 238, 34) // 見出し
    await page.keyboard.insertText('灯台での暮らし')
    await page.keyboard.press('Enter')
    await page.keyboard.insertText('毎晩、日が沈む少し前に灯りをともす。')
    await shoot(page, 'parts-page')
    await page.mouse.move(655, 137)
    await page.mouse.down()
    await page.mouse.move(589, 137, { steps: 10 })
    await shoot(page, 'parts-width', null)
    await page.mouse.up()
    await pause(650)
    await press(page, [627, 119])
    await shoot(page, 'parts-menu', null)
    if (wants('parts-image')) {
      await escape(page)
      await press(page, [230, 184])
      await press(page, [275, 204])
      await page.keyboard.insertText('人物')
      await page.keyboard.press('Enter')
      await pause(700)
      await add(283, 90, 64)
      await page.keyboard.insertText('立ち絵')
      await add(283, 95, 154) // 右に列を追加
      await add(673, 90, 64)
      await shoot(page, 'parts-image')
    }
  },

  async material(url) {
    const page = await open(url)
    const type = async (text) => {
      await page.keyboard.insertText(text)
      await pause(150)
    }
    const key = async (name) => {
      await page.keyboard.press(name)
      await pause(300)
    }
    /** 「/」の一覧から選んで入れる。 */
    const choose = async (name) => {
      await type('/')
      await type(name)
      await key('Enter')
    }
    await write(page)
    await key('Enter')
    await type('　ハルは、灯りを消した。')
    await press(page, RAIL.materials)
    await press(page, ADD.material)
    await press(page, [280, 118])
    await type('港町')
    await key('Enter')

    // テンプレートを作り、それで資料を足す。
    await press(page, [230, 184])
    await press(page, [275, 204])
    await type('人物')
    await key('Enter')
    await choose('こうもく')
    await type('年齢')
    await key('Enter')
    await key('Enter')
    await choose('こうもく')
    await type('仕事')
    await press(page, ADD.material)
    await shoot(page, 'material-new', null)
    await press(page, [280, 150])
    await type('ハル')
    await key('Enter')
    await press(page, [400, 126])
    await type('十七歳')
    await press(page, [570, 126])
    await type('灯台守')
    await key('Enter')
    for (const [name, text] of [
      ['みだし', '性格'],
      ['かじょう', '嘘をつくと、耳を触る。'],
      ['ちぇっく', '父との関係を決める'],
      ['いんよう', '灯りを消しても、いいんですか。'],
    ]) {
      await choose(name)
      await type(text)
      await key('Enter')
      if (name !== 'みだし') await key('Enter')
    }
    await type('港町で生まれた。')
    await shoot(page, 'material-page')
    await key('Enter')
    await type('/')
    await shoot(page, 'material-slash')
    await escape(page)
    await key('Backspace')
    await key('Backspace')
    await key('Home')
    await key('Shift+ArrowRight')
    await key('Shift+ArrowRight')
    await press(page, [425, 312])
    await shoot(page, 'material-link')
    await escape(page)

    await press(page, [325, 17])
    await press(page, [362, 125], { button: 'right' })
    await shoot(page, 'material-mention', null)
    await escape(page)

    // もう1人を足し、2人をフォルダに入れて、一覧表で見る。
    await press(page, ADD.material)
    await press(page, [280, 150])
    await type('ミナ')
    await key('Enter')
    await press(page, [500, 90])
    await type('二十四歳')
    await press(page, [500, 120])
    await type('船乗り')
    await press(page, ADD.folder)
    await type('登場人物')
    await key('Enter')
    for (const y of [206, 240]) {
      await page.mouse.move(150, y)
      await page.mouse.down()
      await page.mouse.move(150, 138, { steps: 10 })
      await page.mouse.up()
      await pause(700)
    }
    await press(page, [150, 138], { button: 'right' })
    await press(page, [215, 157])
    await shoot(page, 'material-table')
  },

  async narrow(url) {
    const page = await open(url, { viewport: { width: 390, height: 844 }, hasTouch: true, isMobile: true })
    const tap = async (...at) => {
      await page.touchscreen.tap(...at)
      await pause(900)
    }
    await shoot(page, 'narrow-shelf-empty', null)
    await tap(216, 576)
    await tap(216, 200)
    await page.keyboard.insertText('　朝の港には、だれもいなかった。')
    await shoot(page, 'narrow-desk', null)
    await tap(20, 18)
    await shoot(page, 'narrow-desk-side', null)
    await tap(20, 778)
    await shoot(page, 'narrow-shelf', null)
    await tap(20, 18)
    await shoot(page, 'narrow-shelf-side', null)
    await tap(20, 818)
    await shoot(page, 'narrow-settings', null)
  },
}

/** 24語を控えて、初めの3語を答える。 */
async function answer(page) {
  await page.evaluate(() => (globalThis.copied = undefined))
  await press(page, [722, 494])
  await page.waitForFunction(() => globalThis.copied)
  const record = await page.evaluate(() => globalThis.copied)
  await press(page, [550, 602])
  const words = record.trim().split('\n').at(-1).split(' ')
  for (const at of [0, 1, 2]) {
    await page.keyboard.insertText(words[at])
    await pause(100)
    if (at < 2) await page.keyboard.press('Tab')
    await pause(100)
  }
  await press(page, [689, 494])
  await pause(2500)
  return record
}

/** `address` のアカウントを作って1作品を書いた端末と、復元コードで加わった端末。 */
async function pair(url, address) {
  const one = await open(url, { fixed: false })
  await logIn(one, address, 1)
  const record = await answer(one)
  await write(one)
  const two = await open(url, { fixed: false })
  await logIn(two, address, 2)
  await press(two, [550, 459])
  await shoot(two, 'login-recovery')
  await type(two, 550, 320, record)
  await two.keyboard.press('Enter')
  await until('作品が2台目に届く', () => kept(two, '朝の港'))
  await pause(1500)
  return { one, two, record }
}

/** 画面に出ている QR の中身。 */
async function readQr(page) {
  const png = (await page.screenshot()).toString('base64')
  const { data, width, height } = await page.evaluate(async (png) => {
    const bytes = Uint8Array.from(atob(png), (each) => each.charCodeAt())
    const image = await createImageBitmap(new Blob([bytes]))
    const canvas = new OffscreenCanvas(image.width, image.height).getContext('2d')
    canvas.drawImage(image, 0, 0)
    const { data } = canvas.getImageData(0, 0, image.width, image.height)
    return { data: Array.from(data), width: image.width, height: image.height }
  }, png)
  return (jsqr.default ?? jsqr)(new Uint8ClampedArray(data), width, height).data
}

/** 設定の「アカウント」を下まで送る。 */
async function scrollAccount(page) {
  await page.mouse.move(700, 400)
  await page.mouse.wheel(0, 3000)
  await pause(800)
}

/** ログインと同期のサーバーが要る場面。別々のアカウントを使うので、並べて進められる。 */
const cloudScenes = {
  /** アカウントを作り、2台目を、番号と QR で加える。 */
  async login(url) {
    const address = 'haruka@example.com'
    const one = await open(url, { fixed: false })
    await shoot(one, 'login-start')
    let send
    const held = new Promise((resolve) => (send = resolve))
    await one.route('**/auth/v1/otp**', async (route) => (await held, await route.continue()), { times: 1 })
    await type(one, 550, 445, address)
    await one.keyboard.press('Enter')
    await shoot(one, 'login-busy')
    send()
    let code
    await until('番号が届く', async () => (code = await cloud.code(address, 1)))
    await pause(2000)
    await shoot(one, 'login-code')
    for (const digit of code === '111111' ? '222222' : '111111') await one.keyboard.press(digit, { delay: 50 })
    await one.keyboard.press('Enter')
    await pause(2000)
    await shoot(one, 'login-code-wrong')
    for (const digit of code) await one.keyboard.press(digit, { delay: 50 })
    await one.keyboard.press('Enter')
    await pause(3000)
    await shoot(one, 'login-words')
    await press(one, [722, 494])
    await press(one, [550, 602])
    await shoot(one, 'login-words-check')
    await press(one, [601, 494])
    await answer(one)
    await write(one)

    // 初めは、同期のサーバーにつながらない。
    const two = await device({ fixed: false })
    let cut = true
    await two.routeWebSocket(/\/sync/, (socket) => (cut ? socket.close() : void socket.connectToServer()))
    await two.goto(url)
    await ready(two)
    await logIn(two, address, 2)
    await shoot(two, 'login-retry')
    cut = false
    await press(two, [550, 457])
    await pause(1500)
    await shoot(two, 'login-join')
    await press(two, [550, 357])
    await shoot(two, 'login-asking')
    await shoot(one, 'notice-ask')
    await press(one, NOTICE)
    await pause(1000)
    await shoot(one, 'notice-approve-code')
    await shoot(two, 'login-number')
    for (const digit of '000000') await one.keyboard.press(digit, { delay: 40 })
    await one.keyboard.press('Enter')
    await pause(1000)
    await shoot(one, 'notice-approve-wrong')
    // 新しい端末がやめると、承認の窓は「承認できませんでした」になる。
    await press(two, [663, 449])
    await press(two, [550, 305])
    await pause(1000)
    await shoot(two, 'login-qr')
    await shoot(one, 'notice-approve-failed')
    await press(one, [698, 399])
    await press(one, NOTICE)
    await pause(1000)
    await shoot(one, 'notice-approve-scan')
    const link = await readQr(two)
    const phone = await one.context().newPage()
    await phone.goto(link)
    await ready(phone)
    await pause(1500)
    await shoot(phone, 'notice-approve-qr')
    await press(phone, [692, 443])
    await pause(1500)
    await shoot(phone, 'notice-approved')
  },

  /** 設定の「アカウント」と、そこから開く窓。もう1台を外す。 */
  async account(url) {
    const { one, two, record } = await pair(url, 'mio@example.com')
    await shoot(one, 'notice-joined')
    await press(one, NOTICE)
    await press(one, RAIL.settings)
    await press(one, SETTINGS.account)
    await shoot(one, 'account-top', [700, 690])
    await scrollAccount(one)
    await shoot(one, 'account-bottom', [700, 690])
    for (const [name, at] of Object.entries(ACCOUNT)) {
      // 作り直す窓は、番号で確かめたあとに出る。
      if (name === 'renew') continue
      await press(one, at)
      await shoot(one, `account-${name}`)
      await escape(one)
    }
    await press(one, ACCOUNT.check)
    await type(one, 550, 320, record)
    await one.keyboard.press('Enter')
    await pause(900)
    await shoot(one, 'account-checked')
    await escape(one)
    await press(one, ACCOUNT.remove)
    await press(one, [736, 412])
    let code
    await until('番号が届く', async () => (code = await cloud.code('mio@example.com', 3)))
    await pause(1000)
    await shoot(one, 'account-prove')
    for (const digit of code) await one.keyboard.press(digit, { delay: 50 })
    await one.keyboard.press('Enter')
    await pause(2500)
    await shoot(two, 'login-removed')
    await press(two, [701, 590])
    await shoot(two, 'login-erase')
    await press(one, ACCOUNT.renew)
    await shoot(one, 'account-renew')
  },

  /** 片方がオフラインの間に、2台で同じ作品に書く。そのあとログアウトし、別のアカウントで入る。 */
  async notice(url) {
    const { one, two } = await pair(url, 'ren@example.com')
    await press(one, NOTICE)
    await press(two, [420, 140])
    await pause(700)
    for (const page of [one, two]) {
      await type(page, 700, 300, '')
      await page.keyboard.press('End')
    }
    await one.context().setOffline(true)
    await pause(1000)
    await one.keyboard.insertText('灯台だけが光っていた。')
    await until('1台目に残る', () => kept(one, '灯台だけ'))
    await pause(1500)
    await shoot(one, 'notice-offline')
    await two.keyboard.insertText('波の音がした。')
    await until('2台目に残る', () => kept(two, '波の音'))
    await pause(2000)
    await one.context().setOffline(false)
    await until('2台目の文が届く', () => kept(one, '波の音'))
    await pause(1500)
    await shoot(one, 'notice-aside')
    await press(one, NOTICE)
    await shoot(one, 'notice-versions')
    await press(one, RAIL.notices)
    await shoot(one, 'notice-list')
    await press(one, RAIL.notices)

    // ログインしている端末で、Google のログインをやめて戻る。
    await two.goto(`${url}/?error=access_denied`)
    await ready(two)
    await shoot(two, 'login-again')

    await press(one, RAIL.settings)
    await press(one, SETTINGS.account)
    await scrollAccount(one)
    await press(one, ACCOUNT['sign-out'])
    await press(one, [687, 418])
    await shoot(one, 'account-sign-out-words')
    await escape(one)
    await press(one, ACCOUNT['sign-out'])
    await press(one, [645, 458])
    await pause(2500)
    await shoot(one, 'login-remains')
    await type(one, 550, 423, 'aoi@example.com')
    await one.keyboard.press('Enter')
    let code
    await until('番号が届く', async () => (code = await cloud.code('aoi@example.com', 1)))
    await pause(1000)
    for (const digit of code) await one.keyboard.press(digit, { delay: 50 })
    await one.keyboard.press('Enter')
    await pause(3000)
    await answer(one)
    await shoot(one, 'login-switch')
  },
}

await mkdir(folder, { recursive: true })
/** `start` で始まる名前の写真を撮るのに要る場面。ログインの写真は、クラウドの3つの場面に分かれている。 */
const picks = (name, start) => start.startsWith(name) || (name in cloudScenes && /^(login|account|notice)/.test(start))
const chosen = (all) => Object.entries(all).filter(([name]) => !wanted.length || wanted.some((start) => picks(name, start)))
/** 場面を並べて進める。 */
async function run(all, url) {
  await Promise.all(
    all.map(async ([name, scene]) => {
      try {
        await scene(url)
        console.log(`ok   ${name}`)
      } catch (error) {
        process.exitCode = 1
        console.log(`FAIL ${name}\n${error.stack}`)
      }
    }),
  )
}
const [offline, online] = [chosen(scenes), chosen(cloudScenes)]
assert(offline.length + online.length, `そういう名前の場面は無い：${wanted.join(' ')}`)
if (offline.length) await run(offline, await serve())
let gateway
if (online.length) {
  gateway = await cloud.gateway()
  await run(online, await serve(cloud.env))
}
if (errors.length) {
  process.exitCode = 1
  console.log(errors.join('\n'))
}
// 途中で失敗したときに、どこで止まったかを見る。
if (process.exitCode) {
  await mkdir(`${root}target/e2e`, { recursive: true })
  await Promise.all(devices.map((page, at) => page.screenshot({ path: `${root}target/e2e/screens-${at}.png` })))
}
await Promise.all(devices.map((page) => page.context().browser().close()))
for (const server of servers) server.kill()
gateway?.close()
