import init, { start } from './fuminel_web.js'

const status = document.querySelector('#status')

function fail(error) {
  console.error(error)
  status.textContent =
    'Fuminel を開けませんでした。接続を確認して、再読み込みしてください。'
}

// 開く途中の Rust の panic は、promise の外で起きることがある。
addEventListener('error', (event) => {
  if (status.isConnected) fail(event.error)
})

try {
  await init()
  start((error) => (error ? fail(error) : status.remove()))
} catch (error) {
  fail(error)
}
