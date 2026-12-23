// 鍵とログインの印を、この端末のブラウザに残す。
//
// 取り出せない鍵（WebCrypto）で包んでから残すので、残したものを写しても、このブラウザの外では開けない。

import { Base, done, finished } from './disk.js'

const STORE = 'keys'
/** 包む鍵の名前。 */
const LOCK = ''

export class Keys {
  #base = new Base('fuminel-keys', STORE)
  /** 先に頼まれたものから順に残す。 */
  #last = Promise.resolve()

  /** 残し終えてから返す。 */
  async #change(change) {
    const transaction = await this.#base.begin('readwrite')
    const finishing = finished(transaction)
    finishing.catch(() => {})
    const result = await change(transaction.objectStore(STORE))
    await finishing
    return result
  }

  async #lock() {
    const store = (await this.#base.begin('readonly')).objectStore(STORE)
    const kept = await done(store.get(LOCK))
    if (kept) return kept
    const lock = await crypto.subtle.generateKey({ name: 'AES-GCM', length: 256 }, false, [
      'encrypt',
      'decrypt',
    ])
    // 作っている間にほかのタブが残していたら、それを使う。上から書くと、それで包んだものを開けなくなる。
    return this.#change(async (store) => {
      const kept = await done(store.get(LOCK))
      if (kept) return kept
      await done(store.put(lock, LOCK))
      return lock
    })
  }

  /** 残したものを、`[名前, 中身]` の並びで返す。開けないものは、無いものとして扱い、消さずにおく。 */
  async all() {
    await this.#last
    const store = (await this.#base.begin('readonly')).objectStore(STORE)
    const [names, values] = await Promise.all([done(store.getAllKeys()), done(store.getAll())])
    const lock = values[names.indexOf(LOCK)]
    const parts = names.map(async (name, at) => {
      if (name === LOCK) return []
      try {
        const { iv, sealed } = values[at]
        const additionalData = new TextEncoder().encode(name)
        const opened = await crypto.subtle.decrypt({ name: 'AES-GCM', iv, additionalData }, lock, sealed)
        return [[name, new Uint8Array(opened)]]
      } catch (error) {
        console.warn(`残した鍵を開けませんでした：${name}`, error)
        return []
      }
    })
    return (await Promise.all(parts)).flat()
  }

  /** `bytes` が `undefined` なら消す。 */
  keep(name, bytes) {
    const keeping = this.#last.then(async () => {
      if (bytes === undefined) {
        await this.#change((store) => done(store.delete(name)))
        return
      }
      const lock = await this.#lock()
      const iv = crypto.getRandomValues(new Uint8Array(12))
      const additionalData = new TextEncoder().encode(name)
      const sealed = await crypto.subtle.encrypt({ name: 'AES-GCM', iv, additionalData }, lock, bytes)
      await this.#change((store) => done(store.put({ iv, sealed }, name)))
    })
    this.#last = keeping.catch(() => {})
    return keeping
  }
}
