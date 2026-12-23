// 鍵とログインの印を、この端末のブラウザに残す。
//
// 取り出せない鍵（WebCrypto）で包んでから残すので、残したものを写しても、このブラウザの外では開けない。

import { done } from './disk.js'

const STORE = 'keys'
/** 包む鍵の名前。 */
const LOCK = ''

export class Keys {
  #opening
  /** 先に頼まれたものから順に残す。 */
  #last = Promise.resolve()

  constructor() {
    const request = indexedDB.open('fuminel-keys', 1)
    request.onupgradeneeded = () => request.result.createObjectStore(STORE)
    this.#opening = done(request)
    this.#opening.catch(() => {})
  }

  async #store(mode) {
    const transaction = (await this.#opening).transaction(STORE, mode, { durability: 'strict' })
    return transaction.objectStore(STORE)
  }

  async #lock() {
    const kept = await done((await this.#store('readonly')).get(LOCK))
    if (kept) return kept
    const lock = await crypto.subtle.generateKey({ name: 'AES-GCM', length: 256 }, false, [
      'encrypt',
      'decrypt',
    ])
    await done((await this.#store('readwrite')).put(lock, LOCK))
    return lock
  }

  /** 残したものを、`[名前, 中身]` の並びで返す。 */
  async all() {
    await this.#last
    const store = await this.#store('readonly')
    const [names, values] = await Promise.all([done(store.getAllKeys()), done(store.getAll())])
    const lock = values[names.indexOf(LOCK)]
    const parts = names.map(async (name, at) => {
      if (name === LOCK) return []
      const { iv, sealed } = values[at]
      const additionalData = new TextEncoder().encode(name)
      const opened = await crypto.subtle.decrypt({ name: 'AES-GCM', iv, additionalData }, lock, sealed)
      return [[name, new Uint8Array(opened)]]
    })
    return (await Promise.all(parts)).flat()
  }

  /** `bytes` が `undefined` なら消す。 */
  keep(name, bytes) {
    const keeping = this.#last.then(async () => {
      if (bytes === undefined) {
        await done((await this.#store('readwrite')).delete(name))
        return
      }
      const lock = await this.#lock()
      const iv = crypto.getRandomValues(new Uint8Array(12))
      const additionalData = new TextEncoder().encode(name)
      const sealed = await crypto.subtle.encrypt({ name: 'AES-GCM', iv, additionalData }, lock, bytes)
      await done((await this.#store('readwrite')).put({ iv, sealed }, name))
    })
    this.#last = keeping.catch(() => {})
    return keeping
  }
}
