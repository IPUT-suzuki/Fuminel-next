// 作品などの中身を、この端末のブラウザに残し（IndexedDB）、残したものをほかのタブに伝える。

const STORE = 'parts'
/** 1つのタブだけで使っていた頃の印を残した所。消すと、その頃から開いたままのタブは、もう書けない。 */
const HOLDER = '#tab'

/** IndexedDB の頼みを、promise にする。 */
export function done(request) {
  return new Promise((resolve, reject) => {
    request.onsuccess = () => resolve(request.result)
    request.onerror = () => reject(request.error)
  })
}

function finished(transaction) {
  return new Promise((resolve, reject) => {
    transaction.oncomplete = resolve
    transaction.onabort = () => reject(transaction.error)
  })
}

/** `prefix` で始まる名前。 */
function range(prefix) {
  return IDBKeyRange.bound(prefix, `${prefix}\uffff`)
}

export class Disk {
  #opening
  #channel = new BroadcastChannel('fuminel-disk')

  constructor() {
    const request = indexedDB.open('fuminel', 1)
    request.onupgradeneeded = () => request.result.createObjectStore(STORE)
    this.#opening = done(request).then(async (base) => {
      await done(base.transaction(STORE, 'readwrite').objectStore(STORE).delete(HOLDER))
      return base
    })
    // 使うときに失敗を伝える。
    this.#opening.catch(() => {})
  }

  /** 名前が `prefix` で始まるものを、`[名前, 中身]` の並びで返す。 */
  async read(prefix) {
    const store = (await this.#opening).transaction(STORE).objectStore(STORE)
    const [names, values] = await Promise.all([
      done(store.getAllKeys(range(prefix))),
      done(store.getAll(range(prefix))),
    ])
    return names.map((name, at) => [name, values[at]])
  }

  /**
   * `[名前, 中身]` をまとめて残す。中身が `undefined` なら消す。途中で失敗したら、1つも残らない。
   *
   * `name` に残っているものが `before` のときだけ残す。違えば、ほかのタブが先に残しているので `false` を返す。
   */
  async write(parts, name, before) {
    const [transaction, store] = await this.#change()
    if (String(await done(store.get(name))) !== String(before)) return false
    for (const [name, value] of parts) {
      if (value === undefined) store.delete(name)
      else store.put(value, name)
    }
    await finished(transaction)
    this.#channel.postMessage({ parts, before })
    return true
  }

  /** 名前が `prefixes` のどれかで始まるものを、まとめて消す。 */
  async erase(prefixes) {
    const [transaction, store] = await this.#change()
    for (const prefix of prefixes) store.delete(range(prefix))
    await finished(transaction)
  }

  async #change() {
    const base = await this.#opening
    const transaction = base.transaction(STORE, 'readwrite', { durability: 'strict' })
    return [transaction, transaction.objectStore(STORE)]
  }

  /** ログインのしかたが変わったので、ほかのタブを開き直す。 */
  reopenOthers() {
    this.#channel.postMessage({ reopen: true })
  }

  /** ほかのタブが残したら `written(parts, before)` を、開き直すことになったら `reopen()` を呼ぶ。 */
  listen(written, reopen) {
    this.#channel.onmessage = ({ data }) => {
      if (data.reopen) reopen()
      else written(data.parts, data.before)
    }
  }
}
