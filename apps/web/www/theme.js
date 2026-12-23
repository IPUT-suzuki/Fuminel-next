// 設定の「明るさ」を、画面を初めて描く前に当てる。本体が `localStorage` に残した値を読む。
try {
  const [, theme] = /brightness=(light|dark)/.exec(localStorage.getItem('fuminel.display')) ?? []
  if (theme) document.documentElement.dataset.theme = theme
} catch {
  // 読めないブラウザの設定では、端末に合わせる。
}
