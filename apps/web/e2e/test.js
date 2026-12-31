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
import { mkdir, readFile } from 'node:fs/promises'
import * as playwright from 'playwright'
import * as cloud from './cloud.js'
import { ARGS, begin, fillHarbor, cropHarbor, insertHarbor, openCrop, resizeHarbor, kept, logIn, ready, root, serve, servers, shortcut, type, until } from './page.js'

const shots = `${root}target/e2e/`

/** 本棚の「続きから」の作品を開く。 */
async function resume(page) {
  await page.mouse.click(420, 140)
  await page.waitForTimeout(1500)
}

/** 執筆面に見えている本文。 */
async function shown(page, x = 700) {
  // WebKit は、空の字を入れると、終わりの改行を消す。押すだけにする。
  await page.mouse.click(x, 500)
  await page.waitForTimeout(500)
  await page.evaluate(() => (globalThis.copied = ''))
  await shortcut(page, 'a')
  await shortcut(page, 'c')
  await page.waitForTimeout(200)
  return page.evaluate(() => globalThis.copied)
}

/** 名前が `name` で始まる文書を、クラウドに送り終えたか。記録の9バイト目が、送っていない変更があるか。 */
function sent(page, name) {
  return page.evaluate(async (name) => {
    const done = (request) => new Promise((resolve) => (request.onsuccess = () => resolve(request.result)))
    const base = await done(indexedDB.open('fuminel'))
    const store = base.transaction('parts').objectStore('parts')
    const notes = await done(store.getAll(IDBKeyRange.bound(`synced/${name}`, `synced/${name}~`)))
    base.close()
    return notes.length > 0 && notes.every((note) => note[8] === 0)
  }, name)
}

/**
 * IME に伝わる、書いている所。ブラウザは、見えない `textarea` の中の字の場所から、変換の窓を出す所を決める。
 * 隣の `div` には、行の中で書いている所より前の字が入っている。
 */
function writingAt(page) {
  return page.evaluate(() => {
    const input = document.querySelector('textarea')
    const { height, width } = input.nextElementSibling.getBoundingClientRect()
    const { left, top } = input.getBoundingClientRect()
    const vertical = getComputedStyle(input).writingMode === 'vertical-rl'
    return { vertical, x: vertical ? left : left + width, y: vertical ? top + height : top }
  })
}

const tests = {
  async '資料のスラッシュから斜めに小見出しを選び、直接入力した Markdown と一緒に開き直せる'({ page, shot }) {
    await begin(page)
    await page.mouse.click(19, 97)
    await page.waitForTimeout(500)
    await type(page, 238, 98, '港町')
    const key = async (name) => {
      await page.keyboard.press(name)
      await page.waitForTimeout(200)
    }
    await key('Enter')
    await page.keyboard.insertText('/')
    await page.waitForTimeout(400)
    await page.mouse.move(380, 128)
    await page.waitForTimeout(300)
    await page.mouse.move(535, 192, { steps: 10 })
    await type(page, 535, 192, '旧市街')
    await until('見出しを選べた', () => kept(page, '### 旧市街'))
    await key('Home')
    await key('Delete')
    await key('End')
    await key('Enter')
    await page.keyboard.insertText('朝は**霧**が出る。')
    await key('Enter')
    await page.keyboard.insertText('／')
    for (const name of ['ArrowRight', 'ArrowDown', 'Enter']) await key(name)
    await page.keyboard.insertText('航路')
    await key('Home')
    await page.keyboard.insertText('#')
    await key('End')
    await key('Enter')
    await page.keyboard.insertText('- [ ] 灯台')
    await until('一覧も太字も残る', async () =>
      (await kept(page, '朝は**霧**が出る。')) && (await kept(page, '### 航路')) && (await kept(page, '[ ] 灯台')))
    await page.reload()
    await ready(page)
    await resume(page)
    await page.mouse.click(19, 97)
    await page.waitForTimeout(500)
    await page.mouse.click(130, 138)
    await page.waitForTimeout(600)
    await shot('live-markdown')
    assert.equal(await shown(page), '## 旧市街\n朝は**霧**が出る。\n### 航路\n- [ ] 灯台')
  },

  async '自作テンプレートの見出しと空の画像を写し、入力した資料だけが変わる'({ page }) {
    let opened = 0
    page.on('filechooser', () => opened++)
    await begin(page)
    await page.mouse.click(19, 97)
    await page.waitForTimeout(500)
    await type(page, 238, 98, 'メモ')
    const key = async (name) => {
      await page.keyboard.press(name)
      await page.waitForTimeout(200)
    }
    await key('Enter')
    await type(page, 230, 184, '道具用')
    await key('Enter')
    await page.keyboard.insertText('# 特徴')
    await key('Enter')
    await page.keyboard.insertText('/')
    for (let i = 0; i < 4; i++) await key('ArrowDown')
    await key('Enter')
    await key('ArrowDown')
    await key('Enter')
    await until('本文幅の50%の空枠を保存', () => kept(page, '!(#p50) '))
    assert.equal(opened, 0)
    await page.mouse.click(238, 98)
    await page.waitForTimeout(500)
    await type(page, 280, 150, '羅針盤')
    await key('Enter')
    await type(page, 500, 105, '北を指す')
    await until('テンプレートの内容を写した', () => kept(page, '# 特徴北を指す'))
    await fillHarbor(page, 656, 170)
    await until('横長の画像を入れても幅の割合は同じ', () => kept(page, '-960x480#p50)'))
    await page.mouse.click(130, 247)
    await page.waitForTimeout(600)
    const template = await shown(page)
    assert(template.includes('# 特徴') && template.includes('![](#p50)') && !template.includes('北を指す'), template)
    assert.equal(await page.locator('#status').count(), 0)
  },

  async '資料の画像を変更しても幅と説明が残り、取り消すと切り抜きも戻る'({ page }) {
    await insertHarbor(page)
    await type(page, 409, 372, '港の風景')
    await page.keyboard.press('Enter')
    await page.keyboard.insertText('航路')
    await resizeHarbor(page)
    await cropHarbor(page)
    await page.mouse.click(882, 558)
    await until('切り抜き済みの画像', () => kept(page, '#p50#c2000,1000,6500,10000) 港の風景'))
    const original = await shown(page, 340)
    const choose = async (press) => {
      const [picker] = await Promise.all([page.waitForEvent('filechooser', { timeout: 8000 }), press()])
      return picker
    }
    // 説明欄から選択を始めてやめても、元の写真が残る。
    await page.mouse.click(375, 460)
    await page.waitForTimeout(300)
    const cancel = await choose(() => page.keyboard.press('Alt+Shift+Enter'))
    await cancel.setFiles([])
    await page.waitForTimeout(500)
    assert.equal(await shown(page, 340), original)
    await page.keyboard.press('ArrowRight')
    const png = await page.evaluate(() => {
      const canvas = Object.assign(document.createElement('canvas'), { width: 480, height: 360 })
      const pen = canvas.getContext('2d')
      pen.fillStyle = '#356b8e'
      pen.fillRect(0, 0, 480, 360)
      return canvas.toDataURL().split(',')[1]
    })
    await page.mouse.move(795, 105)
    await page.waitForTimeout(500)
    const picker = await choose(() => page.mouse.click(795, 105, { delay: 100 }))
    await picker.setFiles({ name: 'sea.png', mimeType: 'image/png', buffer: Buffer.from(png, 'base64') })
    await until('新しい画像の幅と説明', () => kept(page, '-480x360#p50) 港の風景'))
    const changed = await shown(page, 340)
    assert.match(changed, /^!\[港の風景\]\(\w+-480x360#p50\)\n航路$/)
    await shortcut(page, 'z')
    await page.waitForTimeout(500)
    assert.equal(await shown(page, 340), original)
  },

  async '資料の画像の幅を変えて開き直し、拡大しても説明と引用が残る'({ page, shot }) {
    await insertHarbor(page)
    await type(page, 409, 372, '夜明け前の港')
    await page.keyboard.press('Enter')
    await page.keyboard.insertText('＞　灯りが消えたら、北へ向かえ。')
    await until('全角で入力した引用を保存', () => kept(page, '> 灯りが消えたら'))
    await resizeHarbor(page)
    await until('写真の説明と幅を保存', () => kept(page, '-960x480#p50) 夜明け前の港'))
    await page.reload()
    await ready(page)
    await resume(page)
    await page.mouse.click(19, 97)
    await page.waitForTimeout(600)
    await page.mouse.click(130, 138)
    await page.waitForTimeout(1000)
    // 拡大したときに右岸が映る場所。同じ場所を押したときとキーで開いたときで比べる。
    const shore = () => page.screenshot({ clip: { x: 930, y: 410, width: 24, height: 24 } })
    const closed = await shore()
    await page.mouse.click(680, 180, { delay: 100 })
    await page.waitForTimeout(500)
    await shot('image-preview')
    const open = await shore()
    assert(!open.equals(closed))
    await page.keyboard.press('Escape')
    await page.waitForTimeout(500)
    assert((await shore()).equals(closed))
    await page.mouse.click(382, 282)
    await page.waitForTimeout(300)
    await page.keyboard.press('Alt+Enter')
    await page.waitForTimeout(500)
    assert((await shore()).equals(open))
    await page.keyboard.press('Escape')
    await page.waitForTimeout(500)
    assert.match(await shown(page), /!\[夜明け前の港\]\(\w+-960x480#p50\)\n> 灯りが消えたら、北へ向かえ。/)
  },

  async '資料の画像を25%の空枠で置き、端を引いて開き直してから画像を選べる'({ page }) {
    await begin(page)
    await page.mouse.click(19, 97)
    await page.waitForTimeout(500)
    await type(page, 238, 98, '写真')
    await page.keyboard.press('Enter')
    await page.waitForTimeout(500)
    let opened = 0
    page.on('filechooser', () => opened++)
    await page.keyboard.insertText('/画像')
    await page.waitForTimeout(200)
    await page.keyboard.press('ArrowRight')
    await page.keyboard.press('Enter')
    await until('本文幅の25%の空枠', () => kept(page, '!(#p25) '))
    await page.mouse.move(757, 135)
    await page.mouse.down()
    await page.mouse.move(793, 135, { steps: 10 })
    await page.mouse.up()
    await until('端を引いて35%に変更', () => kept(page, '!(#p35) '))
    assert.equal(opened, 0)
    await page.reload()
    await ready(page)
    await resume(page)
    await page.mouse.click(19, 97)
    await page.waitForTimeout(600)
    await page.mouse.click(130, 138)
    await page.waitForTimeout(1000)
    await fillHarbor(page, 680, 130)
    await until('画像を選んでも35%のまま', () => kept(page, '-960x480#p35)'))
    assert.equal(opened, 1)
  },

  async '資料の画像の切り抜きは確定時だけ反映され、元の写真に戻せる'({ page }) {
    await insertHarbor(page)
    await type(page, 409, 372, '夜明け前の港')
    await page.keyboard.press('Enter')
    await page.keyboard.insertText('航路')
    await resizeHarbor(page)
    const original = await shown(page, 340)
    assert.match(original, /-960x480#p50\)\n航路$/)
    await page.keyboard.press('ArrowRight')
    const shore = () => page.screenshot({ clip: { x: 1040, y: 410, width: 24, height: 24 } })
    const closed = await shore()
    await cropHarbor(page)
    await page.mouse.click(882, 558)
    await until('枠を縮めて移した範囲', () => kept(page, '#p50#c2000,1000,6500,10000) 夜明け前の港'))
    await page.waitForTimeout(500)
    assert((await shore()).equals(closed), '切り抜きの下に拡大表示が残らない')
    const cropped = original.replace('#p50', '#p50#c2000,1000,6500,10000')
    assert.equal(await shown(page, 340), cropped)
    await openCrop(page)
    await page.mouse.click(858, 140)
    await page.keyboard.press('Escape')
    await page.waitForTimeout(500)
    assert.equal(await shown(page, 340), cropped)
    await openCrop(page)
    await page.mouse.click(858, 140)
    await page.mouse.click(882, 558)
    await page.waitForTimeout(500)
    assert.equal(await shown(page, 340), original)
    await shortcut(page, 'z')
    await page.waitForTimeout(500)
    assert.equal(await shown(page, 340), cropped)
  },

  async '資料の空枠へ貼り付け、キーで幅を調整し、次の枠にはドロップできる'({ page }) {
    await begin(page)
    await page.mouse.click(19, 97)
    await page.waitForTimeout(500)
    await type(page, 238, 98, '写真')
    await page.keyboard.press('Enter')
    await page.waitForTimeout(500)
    const addSlot = async () => {
      await page.keyboard.insertText('/画像')
      await page.waitForTimeout(200)
      for (const key of ['ArrowRight', 'ArrowDown', 'ArrowDown', 'Enter']) await page.keyboard.press(key)
      await page.waitForTimeout(500)
    }
    const send = (drop) => page.evaluate(async (drop) => {
      const canvas = Object.assign(document.createElement('canvas'), { width: drop ? 640 : 560, height: 280 })
      const blob = await new Promise((resolve) => canvas.toBlob(resolve))
      const data = new DataTransfer()
      data.items.add(new File([blob], 'photo.png', { type: 'image/png' }))
      const event = drop
        ? new DragEvent('drop', { dataTransfer: data, clientX: 668, clientY: 434, bubbles: true, cancelable: true })
        : new ClipboardEvent('paste', { clipboardData: data, bubbles: true, cancelable: true })
      return !document.activeElement.dispatchEvent(event)
    }, drop)
    await addSlot()
    await until('空枠', () => kept(page, '!() '))
    assert(await send(false))
    await until('貼り付けた画像', () => kept(page, '-560x280)'))
    await page.keyboard.press('Alt+-')
    await until('キーで縮小', () => kept(page, '-560x280#p70)'))
    await page.keyboard.press('Alt+0')
    await page.waitForTimeout(500)
    await page.keyboard.press('Enter')
    await addSlot()
    assert(await send(true))
    await until('ドロップした画像', () => kept(page, '-640x280)'))
    assert.match(await shown(page, 340), /^!\[\]\(\w+-560x280\)\n!\[\]\(\w+-640x280\)$/)
  },

  async '分割した資料に触れた後の入力は隣の原稿に入らない'({ page }) {
    await begin(page)
    await page.keyboard.insertText('風の音')
    await shortcut(page, '\\')
    await page.waitForTimeout(700)
    await page.mouse.click(19, 97)
    await page.waitForTimeout(500)
    await page.mouse.click(238, 98)
    await page.waitForTimeout(500)
    await page.keyboard.insertText('設定')
    await page.keyboard.press('Enter')
    await page.waitForTimeout(700)
    await type(page, 470, 100, '強い')
    await until('左の話に書ける', () => kept(page, '強い'))
    await type(page, 840, 140, '資料への入力')
    await page.waitForTimeout(500)
    await until('右の資料にも書ける', () => kept(page, '資料への入力'))

    assert.equal(await shown(page, 460), '風の音強い')
    assert.equal(await page.locator('#status').count(), 0)
  },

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
      // 遅い機械では、閉じる前にふつうの保存が済むことがある。控えだけに残っている所で閉じる。
      let text
      for (let time = 0; ; time++) {
        text = `${how}${time}`
        await page.keyboard.insertText(text)
        await page.waitForTimeout(100)
        if (!(await kept(page, text))) break
        assert(time < 9, `${how}：閉じる前に、いつも残ってしまう`)
      }
      page = await go(page)
      await ready(page)
      await resume(page)
      await until(`${how}直前に書いた文が残る`, () => kept(page, text))
      const all = await shown(page)
      assert.equal(all.split(text).length, 2, all)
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

    // 同じ段落に同時に書くと、あとから残したほうになり、どちらのタブも同じ文になる。
    await type(page, 700, 500, '')
    await type(second, 700, 500, '')
    await Promise.all([page.keyboard.insertText('泣いていた'), second.keyboard.insertText('記憶している')])
    await until('どちらのタブも同じ文になる', async () => {
      const [text, other] = [await shown(page), await shown(second)]
      return text === other && /泣いていた|記憶している/.test(text)
    })

    // 片方を閉じても、もう片方で続けられる。
    await type(second, 700, 500, '吾輩はここで')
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
  async '縦書きの変換中に別の行を押しても、字が二重にならない'({ page }) {
    const input = await page.context().newCDPSession(page)
    const compose = async (text) => {
      await input.send('Input.imeSetComposition', { text, selectionStart: text.length, selectionEnd: text.length })
      await page.waitForTimeout(300)
    }
    await begin(page)
    await shortcut(page, 'e')
    await page.waitForTimeout(700)
    await page.keyboard.insertText('山川')
    await page.keyboard.press('Enter')
    await page.keyboard.insertText('海')
    await compose('にほ')
    // 1行目。書いている行の右にある。
    const { x, y } = await writingAt(page)
    await page.mouse.click(x + 40, y)
    await page.waitForTimeout(300)
    await compose('にほん')
    await input.send('Input.insertText', { text: '日本' })
    await page.waitForTimeout(300)
    assert.equal(await shown(page), '山川\n海日本')
  },

  async '変換の窓が、どの欄でも書いている所に出る'({ page }) {
    const input = await page.context().newCDPSession(page)
    /** 変換している字を `text` にして、窓が `right` な所に出るまで待つ。遅れて出たら、かかった時間を書く。 */
    const compose = async (text, what, right) => {
      await input.send('Input.imeSetComposition', { text, selectionStart: text.length, selectionEnd: text.length })
      await page.waitForTimeout(300)
      const start = Date.now()
      let at = await writingAt(page)
      while (!right(at)) {
        assert(Date.now() - start < 10_000, `${what}：待っても、窓が ${JSON.stringify(at)} に出ている`)
        await page.waitForTimeout(50)
        at = await writingAt(page)
      }
      const late = Date.now() - start
      if (late > 50) console.log(`     ${what}：窓が、いつもより ${late} ミリ秒遅れて出た`)
      return at
    }
    const commit = async (text) => {
      await input.send('Input.insertText', { text })
      await page.waitForTimeout(300)
    }
    const near = (want) => (at) => Math.abs(at.x - want.x) <= 2 && Math.abs(at.y - want.y) <= 2
    const within = (left, right, top, bottom) => (at) =>
      !at.vertical && at.x > left && at.x < right && at.y > top && at.y < bottom
    await begin(page)

    // 横書き。字の大きさは17で、本文の1字目は (353, 92) の辺りにある。
    const first = await compose('か', '横書き', within(330, 370, 60, 110))
    await commit('かきくけこ')
    await compose('さ', '横書きの続き', near({ x: first.x + 17 * 5, y: first.y }))
    await commit('さ')

    // 目次の検索。
    await page.mouse.click(150, 58)
    await page.waitForTimeout(300)
    await compose('か', '目次の検索', within(60, 100, 40, 75))
    await commit('')

    // 縦書き。
    await page.mouse.click(700, 300)
    await shortcut(page, 'a')
    await shortcut(page, 'e')
    await page.waitForTimeout(700)
    const top = await compose('か', '縦書き', (at) => at.vertical)
    await commit('か'.repeat(28))
    await compose('い', '縦書きの続き', near({ x: top.x, y: top.y + 17 * 28 }))
    // 変換したまま次の行に入っても、欄は縦書きのまま。横書きに変わると、Windows の Chrome は変換を取り消す。
    for (const text of ['いろ', 'いろは', 'いろはに', 'いろはにほ', 'いろはにほへ']) {
      await compose(text, text, (at) => at.vertical)
    }
    // 折り返したあとの窓は、書いている行の頭に出る。先に入れた6字の分だけ、`top` より上。
    const wrapped = near({ x: top.x - 32, y: top.y - 17 * 6 })
    await compose('いろはにほへと', '縦書きの次の行', (at) => at.vertical && wrapped(at))
    await commit('')

    /** `x`・`y` を押して、動きが止まるのを待つ。 */
    const press = async (x, y, options) => {
      await page.mouse.click(x, y, options)
      await page.waitForTimeout(800)
    }
    // 話の名前を変える欄。
    await press(150, 171, { button: 'right' })
    await press(215, 229)
    await compose('か', '話の名前', within(55, 75, 190, 215))
    await commit('か')
    await page.keyboard.press('Enter')

    // 新しい資料の、名前の欄。
    await press(19, 97)
    await press(238, 98)
    await compose('か', '資料の名前', within(55, 95, 125, 183))
    await commit('か')
    await page.keyboard.press('Enter')

    const row = await compose('か', '資料の行', within(310, 333, 70, 116))
    await commit('かき')
    await compose('く', '資料の行の続き', near({ x: row.x + 30, y: row.y }))
    await commit('く')
    await page.keyboard.press('Enter')
    await commit('## ')
    await compose('み', '資料の見出し', within(337, 366, 110, 140))
    await commit('港')
    await page.keyboard.press('Enter')
    await commit('/')
    await page.keyboard.press('ArrowUp')
    await page.keyboard.press('Enter')
    await page.waitForTimeout(600)
    await compose('か', 'リンク先', within(360, 400, 250, 420))
    await commit('')
    await page.keyboard.press('Escape')
    await page.waitForTimeout(500)
    await commit('/')
    for (let i = 0; i < 5; i++) await page.keyboard.press('ArrowDown')
    await page.keyboard.press('Enter')
    await page.waitForTimeout(400)
    await compose('か', '表のマス', within(317, 342, 149, 191))
    await commit('か')
    await page.keyboard.press('Tab')
    await compose('か', '表の隣のマス', within(550, 585, 149, 191))
    await commit('か')

    await press(412, 124)
    await page.keyboard.press('End')
    await page.keyboard.press('Enter')
    await commit('/画像')
    for (const key of ['ArrowRight', 'ArrowDown', 'ArrowDown', 'Enter']) await page.keyboard.press(key)
    await page.waitForTimeout(400)
    await compose('か', '空枠の画像の説明', within(310, 340, 250, 306))
    await commit('港の地図')

    // フォルダを足して、一覧表を絞り込む欄。
    await press(210, 98)
    await page.keyboard.press('Enter')
    await press(150, 138, { button: 'right' })
    await press(215, 157)
    await press(500, 82)
    await compose('か', '一覧表の絞り込み', within(310, 335, 65, 100))
    await commit('')

    // 付箋。設定でプラグインをオンにし、右の端の束から引き出す。
    await press(19, 657)
    await press(120, 158)
    await press(641, 174)
    await press(19, 58)
    await page.mouse.move(1092, 500)
    await page.waitForTimeout(700)
    await page.mouse.move(1080, 505)
    await page.mouse.down()
    await page.mouse.move(850, 300, { steps: 15 })
    await page.mouse.up()
    await page.waitForTimeout(900)
    await compose('か', '付箋', within(815, 835, 308, 330))
    await commit('か')

    // 本棚の検索。
    await shortcut(page, 'o')
    await page.waitForTimeout(900)
    await press(390, 314)
    await compose('か', '本棚の検索', within(315, 335, 295, 318))
    await commit('')

    // 作品を削除する窓の、作品名の欄。本棚を一覧にしてから開く。
    await page.mouse.click(537, 313)
    await page.waitForTimeout(700)
    await page.mouse.click(700, 428, { button: 'right' })
    await page.waitForTimeout(700)
    await page.mouse.click(735, 517)
    await page.waitForTimeout(700)
    await compose('か', '削除する作品の名前', within(360, 400, 360, 405))
  },

  async '画面の版が替わっても、出たときに読んだ書体が残る'({ page }) {
    await page.evaluate(() => navigator.serviceWorker.ready)
    const kept = await page.evaluate(async () => {
      const fonts = (await caches.keys()).find((name) => name.startsWith('fuminel-fonts-'))
      await (await caches.open(fonts)).put('./more', new Response('書体'))
      await caches.open('fuminel-0123456789abcdef')
      await caches.open('fuminel-fonts-0123456789abcdef')
      await (await navigator.serviceWorker.ready).unregister()
      return fonts
    })
    await page.reload()
    await ready(page)
    await until('前の版のファイルと、替わった書体は消える', () => {
      return page.evaluate(async () => !(await caches.keys()).some((name) => name.endsWith('0123456789abcdef')))
    })
    assert(await page.evaluate(async (fonts) => !!(await (await caches.open(fonts)).match('./more')), kept))
  },

  async '混んでいて断られても、端末に空きが無くても開ける'({ page, context }) {
    await page.evaluate(() => navigator.serviceWorker.ready)
    const [worker] = context.serviceWorkers()
    await worker.evaluate(() => {
      globalThis.asked = fetch
      globalThis.fetch = async () => new Response('', { status: 429 })
    })
    await page.reload()
    await ready(page)
    await worker.evaluate(async () => {
      globalThis.fetch = asked
      Cache.prototype.put = async () => {
        throw new DOMException('', 'QuotaExceededError')
      }
      for (const name of await caches.keys()) await caches.delete(name)
    })
    await page.reload()
    await ready(page)
    // 何も残せていないまま、開けた。
    assert(!(await page.evaluate(() => caches.match(document.querySelector('script[src*="main.js"]').src))))
  },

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
    await page.keyboard.press('Enter')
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
    await page.mouse.click(550, 602)
    await page.waitForTimeout(300)
    await page.mouse.click(722, 494)
    await page.waitForFunction(() => globalThis.copied)
    const record = await page.evaluate(() => globalThis.copied)
    const downloading = page.waitForEvent('download')
    await page.mouse.click(550, 494)
    const file = await downloading
    assert.match(file.suggestedFilename(), /^Fuminel-復元コード-\d{4}-\d\d-\d\d\.txt$/)
    assert.equal(await readFile(await file.path(), 'utf8'), `\ufeff${record}`)
    const words = record.trim().split('\n').at(-1).split(' ')
    assert.equal(words.length, 24)
    // 印刷の画面は台本から閉じられないので、開く代わりに、紙に出る語を読む。
    await page.evaluate(() => {
      window.print = () => {
        globalThis.printed = [...document.querySelectorAll('#paper li')].map((word) => word.innerText)
        dispatchEvent(new Event('afterprint'))
      }
    })
    await page.mouse.click(372, 494)
    await page.waitForFunction(() => globalThis.printed)
    assert.deepEqual(await page.evaluate(() => globalThis.printed), words)
    assert(!(await page.evaluate(() => document.querySelector('#paper'))))
    await shot('cloud-saved')
    await page.mouse.click(550, 602)
    await page.waitForTimeout(500)
    for (const at of [0, 1, 2]) {
      await page.keyboard.insertText(words[at])
      await page.waitForTimeout(100)
      if (at < 2) await page.keyboard.press('Tab')
      await page.waitForTimeout(100)
    }
    await page.mouse.click(689, 494)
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
    await page.mouse.click(130, 632)
    await until('端末を覚える', () => page.evaluate(() => {
      const known = Object.keys(localStorage).find((name) => name.startsWith('fuminel.devices-'))
      return localStorage.getItem(known).split(' ').length === 2
    }))
    await until('済んだお知らせも残る', () => kept(page, 'このアカウントに加わりました'))
    await type(page, 700, 300, '')
    await page.keyboard.press('End')

    await resume(other)
    await page.keyboard.insertText('名前はまだ無い。')
    await until('続きが、2台目に届く', () => kept(other, '名前はまだ無い。'))

    // 書き続けている間も、残す前の文が2台目に出る。残ったあとも、同じ文になる。
    await page.keyboard.press('Enter')
    const writing = (async () => {
      for (const letter of 'とんと見当がつかぬ') {
        await page.keyboard.insertText(letter)
        await page.waitForTimeout(400)
      }
    })()
    await until('残す前の文が、2台目に出る', async () => /名前はまだ無い。\nとんと/.test(await shown(other)))
    assert.equal(await kept(other, 'とんと'), false)
    await writing
    await until('書き終えた文が、2台目に届く', () => kept(other, 'とんと見当がつかぬ'))
    assert.match(await shown(other), /名前はまだ無い。\nとんと見当がつかぬ$/)

    // つながっていない間に、ほかの端末が書き進める。
    await context.setOffline(true)
    await page.keyboard.insertText('どこで生れたか')
    await until('手元に残る', () => kept(page, 'どこで生れたか'))
    await type(other, 700, 300, 'ニャーニャー')
    await until('手元に残る', () => kept(other, 'ニャーニャー'))
    await until('ほかの端末が書いた文を送り終える', () => sent(other, 'work-'))
    await context.setOffline(false)
    for (const one of [page, other]) {
      await until('オフラインで書いた分も、バージョンに残る', async () => {
        return (await kept(one, 'どこで生れたか')) && (await kept(one, 'ニャーニャー'))
      })
      const text = await shown(one)
      assert(text.includes('ニャーニャー') && !text.includes('どこで生れたか'), text)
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
    // 同じ段落に続けて書くと、あとから届いたほうだけが残るので、新しい段落に書く。
    await type(other, 700, 500, '')
    await other.keyboard.press('Enter')
    await other.keyboard.insertText('人間というもの')
    for (const one of [page, second]) {
      await until('2台目で書いた文が、どちらのタブにも届く', async () => {
        return (await shown(one)).includes('人間というもの')
      })
    }
    await shot('cloud-tabs', second)
    await second.close()

    // つながっていない間に、ほかの端末で消された作品の文は、お知らせを閉じるまで残る。
    await context.setOffline(true)
    await type(page, 700, 500, '煮て食う')
    await until('手元に残る', () => kept(page, '煮て食う'))
    await shortcut(other, 'o')
    await other.waitForTimeout(900)
    await other.mouse.click(537, 313)
    await other.waitForTimeout(700)
    await other.mouse.click(700, 428, { button: 'right' })
    await other.waitForTimeout(700)
    await other.mouse.click(735, 517)
    await other.waitForTimeout(900)
    await other.keyboard.insertText('無題の作品')
    await other.keyboard.press('Enter')
    await until('消した端末から消える', async () => !(await kept(other, '人間というもの')))
    await until('消したことを送り終える', () => sent(other, 'library'))
    await context.setOffline(false)
    await until('消された作品の名前が、端末に残る', () => page.evaluate(async () => {
      const done = (request) => new Promise((resolve) => (request.onsuccess = () => resolve(request.result)))
      const base = await done(indexedDB.open('fuminel'))
      const names = await done(base.transaction('parts').objectStore('parts').getAllKeys())
      base.close()
      return names.some((name) => /^summary\/.*\/name$/.test(name))
    }))
    await page.reload()
    await ready(page)
    let saved
    page.once('download', (download) => (saved = download))
    await until('お知らせから書き出せる', async () => {
      await page.mouse.click(130, 632)
      await page.waitForTimeout(1000)
      return saved
    })
    await shot('cloud-gone')
    assert.match(await readFile(await saved.path(), 'utf8'), /煮て食う/)
    await page.mouse.click(385, 493)
    await until('閉じると消える', async () => !(await kept(page, '煮て食う')))
  },

  async 'ログアウトするときに、送り終えた作品だけを端末から消せる'({ open, shot }) {
    for (const all of [true, false]) {
      const page = await open()
      await logIn(page, `${crypto.randomUUID()}@example.com`, 1)
      await page.mouse.click(722, 494)
      await page.waitForFunction(() => globalThis.copied)
      const record = await page.evaluate(() => globalThis.copied)
      await page.waitForTimeout(500)
      await page.mouse.click(550, 602)
      await page.waitForTimeout(500)
      const words = record.trim().split('\n').at(-1).split(' ')
      for (const at of [0, 1, 2]) {
        await page.keyboard.insertText(words[at])
        await page.waitForTimeout(100)
        if (at < 2) await page.keyboard.press('Tab')
        await page.waitForTimeout(100)
      }
      await page.mouse.click(689, 494)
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
      await until('書いた文を送り終える', () => sent(page, 'work-'))
      await page.waitForTimeout(1000)
      await page.mouse.click(349, 253)
      await type(page, 550, 360, record)
      if (!all) await page.evaluate(unsend)
      await shot(`cloud-sign-out-${all}`, page)
      await page.mouse.click(716, 483)
      await until('鍵が消える', () => page.evaluate(signedOut))
      if (all) await until('送り終えた作品が消える', async () => !(await kept(page, '吾輩は猫である。')))
      else {
        // 消えないことは、少し待って確かめる。
        await page.waitForTimeout(3000)
        assert(await kept(page, '吾輩は猫である。'))
      }
      await shot(`cloud-signed-out-${all}`, page)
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
