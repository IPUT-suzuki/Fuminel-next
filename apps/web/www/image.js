// 画像を選んでもらって縮めることと、残した画像を画素にすること。

/** 縮めた画像の質。文字の入った画像でも読めるくらい。 */
const QUALITY = 0.82

/** 画像を選んでもらい、長い辺を `side` までに縮めて `[中身, 横, 縦]` を返す。やめたら `undefined`。 */
export async function pick(side) {
  // 押した知らせが、Rust から呼ばれている途中に届かないように、返してから開く。
  await undefined
  const file = await choose()
  return file && shrink(file, side)
}

/** 画像を受け取れる資料だけで扱う。ほかの欄での貼り付けはそのまま通す。 */
export function listen(receive) {
  const accept = (event) => {
    const data = event.clipboardData ?? event.dataTransfer
    const file = Array.from(data?.files ?? []).find((file) => file.type.startsWith('image/'))
    if (!file || !receive((side) => shrink(file, side), event.clientX, event.clientY)) return
    event.preventDefault()
    event.stopImmediatePropagation()
  }
  addEventListener('paste', accept, true)
  addEventListener('drop', accept, true)
}

function choose() {
  const input = Object.assign(document.createElement('input'), { type: 'file', accept: 'image/*' })
  input.hidden = true
  // ページの中に無いと、選んでも知らせの来ないブラウザがある。
  document.body.append(input)
  const chosen = new Promise((resolve) => {
    input.onchange = () => resolve(input.files[0])
    input.oncancel = () => resolve()
  })
  input.click()
  return chosen.finally(() => input.remove())
}

/** 画素から作り直すので、撮った場所や日時は残らない。 */
async function shrink(file, side) {
  const image = await createImageBitmap(file)
  const scale = Math.min(1, side / Math.max(image.width, image.height))
  const [width, height] = [image.width, image.height].map((n) => Math.max(1, Math.round(n * scale)))
  const canvas = new OffscreenCanvas(width, height)
  const context = canvas.getContext('2d')
  context.imageSmoothingQuality = 'high'
  context.drawImage(image, 0, 0, width, height)
  image.close()
  let blob = await canvas.convertToBlob({ type: 'image/webp', quality: QUALITY })
  if (blob.type !== 'image/webp') {
    // Safari は WebP を書けない。JPEG には透明が無いので、白に重ねる。
    context.globalCompositeOperation = 'destination-over'
    context.fillStyle = '#fff'
    context.fillRect(0, 0, width, height)
    blob = await canvas.convertToBlob({ type: 'image/jpeg', quality: QUALITY })
  }
  return [new Uint8Array(await blob.arrayBuffer()), width, height]
}

/** 縮めた画像を `[横, 縦, 画素]` にする。画素は、赤・緑・青・透明の順。 */
export async function decode(bytes) {
  const image = await createImageBitmap(new Blob([bytes]))
  const { width, height } = image
  const context = new OffscreenCanvas(width, height).getContext('2d', { willReadFrequently: true })
  context.drawImage(image, 0, 0)
  image.close()
  return [width, height, new Uint8Array(context.getImageData(0, 0, width, height).data.buffer)]
}
