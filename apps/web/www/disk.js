// 作品などの中身を、この端末のブラウザに残し（IndexedDB）、残したものをほかのタブに伝える。

const STORE = 'parts'
/** 1つのタブだけで使っていた頃の印を残した所。消すと、その頃から開いたままのタブは、もう書けない。 */
const HOLDER = '#tab'
/** 選んで消したことがある印の、名前の頭（`host.rs` の `ERASED`）。ブラウザが中身を消すと、これも消える。 */
const ERASED = '#erased/'

/** IndexedDB の頼みを、promise にする。 */
export function done(request) {
  return new Promise((resolve, reject) => {
    request.onsuccess = () => resolve(request.result)
    request.onerror = () => reject(request.error)
  })
}

/** まとめて残し終えるのを待つ。1つでも残せなければ、失敗にする。 */
export function finished(transaction) {
  return new Promise((resolve, reject) => {
    transaction.oncomplete = resolve
    transaction.onabort = () => reject(transaction.error ?? new Error('途中で取り消されました'))
  })
}

/** IndexedDB への接続。裏に回っている間などに切れたら、つなぎ直す。 */
export class Base {
  #name
  #store
  #opened
  #opening

  /** `opened` は、開いてから初めに1度ずつすること。 */
  constructor(name, store, opened = async () => {}) {
    this.#name = name
    this.#store = store
    this.#opened = opened
    // 使うときに失敗を伝える。
    this.#open().catch(() => {})
  }

  #open() {
    const opening = this.#connect()
    this.#opening = opening
    // 開けなければ、次に使うときにもう一度試す。
    opening.catch(() => this.#forget(opening))
    return opening
  }

  #forget(opening) {
    if (this.#opening === opening) this.#opening = undefined
  }

  async #connect() {
    const request = indexedDB.open(this.#name, 1)
    request.onupgradeneeded = () => request.result.createObjectStore(this.#store)
    const base = await done(request)
    const opening = this.#opening
    base.onclose = () => this.#forget(opening)
    // ほかのタブが新しい Fuminel で形を変えるときに、じゃまをしない。
    base.onversionchange = () => {
      base.close()
      this.#forget(opening)
    }
    await this.#opened(base)
    return base
  }

  /** 読み書きを始める。 */
  async begin(mode) {
    const opening = this.#opening ?? this.#open()
    const start = (base) => {
      const transaction = base.transaction(this.#store, mode, { durability: 'strict' })
      // Safari は、切れたことをこのエラーでだけ知らせることがある。
      transaction.addEventListener('abort', () => {
        if (transaction.error?.name === 'UnknownError') this.#forget(this.#opening)
      })
      return transaction
    }
    const base = await opening
    try {
      return start(base)
    } catch {
      // 知らされずに切れていた。
      this.#forget(opening)
      return start(await (this.#opening ?? this.#open()))
    }
  }
}

/** `prefix` で始まる名前。 */
function range(prefix) {
  return IDBKeyRange.bound(prefix, `${prefix}\uffff`)
}

export class Disk {
  #base = new Base('fuminel', STORE, (base) => {
    return done(base.transaction(STORE, 'readwrite').objectStore(STORE).delete(HOLDER))
  })
  #channel = new BroadcastChannel('fuminel-disk')

  /** 名前が `prefix` で始まるものを、`[名前, 中身]` の並びで返す。 */
  async read(prefix) {
    const store = (await this.#base.begin('readonly')).objectStore(STORE)
    const [names, values] = await Promise.all([
      done(store.getAllKeys(range(prefix))),
      done(store.getAll(range(prefix))),
    ])
    return names.map((name, at) => [name, values[at]])
  }

  /** 残してあるものの、すべての名前。 */
  async names() {
    return done((await this.#base.begin('readonly')).objectStore(STORE).getAllKeys())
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
    for (const prefix of prefixes) {
      store.delete(range(prefix))
      store.put(new Uint8Array([1]), ERASED + prefix)
    }
    await finished(transaction)
  }

  async #change() {
    const transaction = await this.#base.begin('readwrite')
    return [transaction, transaction.objectStore(STORE)]
  }

  /** 空きが少なくなったときなどに、ブラウザが作品を消さないように頼む。約束されたら `true`。 */
  async lasts() {
    return (await navigator.storage?.persist?.()) ?? false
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
