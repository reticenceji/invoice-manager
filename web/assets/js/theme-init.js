/* 首屏绘制前先应用主题，避免深色模式启动时先闪一下白屏。
 * 完整逻辑（切换、跟随系统）在 theme.js；这里只做最小初始化。 */
(function () {
  var preference = 'system';
  try {
    preference = localStorage.getItem('ui.theme') || 'system';
  } catch (e) {
    /* localStorage 不可用时按系统偏好 */
  }
  var dark =
    preference === 'dark' ||
    (preference !== 'light' && window.matchMedia('(prefers-color-scheme: dark)').matches);
  document.documentElement.dataset.theme = dark ? 'dark' : 'light';
})();
