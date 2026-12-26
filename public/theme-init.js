// 首屏绘制前同步初始化明暗主题与皮肤属性，消除深色模式启动闪白，同时避免内联脚本以便启用严格 CSP。
(function () {
  var t = 'dark';
  var s = 'obsidian';
  try {
    var saved = localStorage.getItem('rustmusic-theme');
    if (saved === 'light' || saved === 'dark') t = saved;
    else if (saved === 'system') {
      t = window.matchMedia('(prefers-color-scheme: dark)').matches ? 'dark' : 'light';
    }
    var savedStyle = localStorage.getItem('rustmusic-style');
    if (savedStyle) s = savedStyle;
  } catch (_e) {
    /* localStorage 不可用时使用默认深色主题 */
  }
  document.documentElement.dataset.theme = t;
  document.documentElement.dataset.style = s;
})();
