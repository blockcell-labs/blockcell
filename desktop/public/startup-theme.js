(() => {
  let theme = new URLSearchParams(location.search).get('theme');
  if (theme !== 'light' && theme !== 'dark') {
    try {
      theme = localStorage.getItem('blockcell.desktop.theme');
    } catch {
      theme = null;
    }
  }
  if (theme !== 'light' && theme !== 'dark') theme = window.__BLOCKCELL_THEME__;
  document.documentElement.dataset.theme = theme === 'light' ? 'light' : 'dark';
})();
