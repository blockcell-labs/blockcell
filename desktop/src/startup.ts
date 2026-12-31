import { appearance, initialTheme } from './lib/appearance';
import { isTauri, syncWindowTheme } from './lib/tauri';

const theme = initialTheme();
document.documentElement.dataset.theme = theme;
if (isTauri()) {
  window.addEventListener('load', () => {
    void syncWindowTheme(theme, appearance('theme') === theme);
  }, { once: true });
}

void import('./main').catch(error => {
  console.error('BlockCell Desktop 启动失败', error);
  const status = document.querySelector('.boot-content [role="status"]');
  if (status) status.textContent = '界面加载失败，请重新启动 BlockCell。';
});
