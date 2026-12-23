// 作品などの中身を、この端末のブラウザに残す（IndexedDB）。

const STORE = 'parts'

function done(request) {
  return new Promise((resolve, reject) => {
    request.onsuccess = () => resolve(request.result)
    request.onerror = () => reject(request.error)
  })
}

export class Disk {
  #opening
  #closed = false

  constructor() {
    const request = indexedDB.open('fuminel', 1)
    request.onupgradeneeded = () => request.result.createObjectStore(STORE)
    this.#opening = done(request)
    // 使うときに失敗を伝える。
    this.#opening.catch(() => {})
  }

  /** 名前が `prefix` で始まるものを、`[名前, 中身]` の並びで返す。 */
  async read(prefix) {
    const store = (await this.#opening).transaction(STORE).objectStore(STORE)
    const range = IDBKeyRange.bound(prefix, `${prefix}\uffff`)
    const [names, values] = await Promise.all([
      done(store.getAllKeys(range)),
      done(store.getAll(range)),
    ])
    return names.map((name, at) => [name, values[at]])
  }

  /** `[名前, 中身]` をまとめて残す。中身が `undefined` なら消す。途中で失敗したら、1つも残らない。 */
  async write(parts) {
    const base = await this.#opening
    if (this.#closed) throw new Error('ほかのタブで開いています')
    const transaction = base.transaction(STORE, 'readwrite', { durability: 'strict' })
    const store = transaction.objectStore(STORE)
    for (const [name, value] of parts) {
      if (value === undefined) store.delete(name)
      else store.put(value, name)
    }
    await new Promise((resolve, reject) => {
      transaction.oncomplete = resolve
      transaction.onabort = () => reject(transaction.error)
    })
  }

  /** このあとは、何も書かせない。 */
  close() {
    this.#closed = true
  }
}
