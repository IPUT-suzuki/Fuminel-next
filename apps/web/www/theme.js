// 設定の「明るさ」を、画面を初めて描く前に当てる。本体が `localStorage` に残した値を読む。
try {
  const [, theme] = /brightness=(light|dark)/.exec(localStorage.getItem('fuminel.display')) ?? []
  if (theme) document.documentElement.dataset.theme = theme
} catch {
  // 読めないブラウザの設定では、端末に合わせる。
}

// 開くのを待つ印を出す。本体（main.js と、そこから読むもの）を読めなければ、開けなかったことに替える。
// このファイルも読めなければ、初めから開けなかったことが出る。どちらも index.html に書いてある。
const { dataset } = document.documentElement
dataset.loading = ''
addEventListener('error', ({ target }) => target.type === 'module' && delete dataset.loading, true)
