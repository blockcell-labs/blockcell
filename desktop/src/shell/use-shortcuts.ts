import { useEffect } from 'react';
import { store } from '../lib/store';
import { NAV } from '../lib/nav';

function focusSearch() {
  const toggle = document.querySelector<HTMLButtonElement>('.session-toggle');
  if (toggle) {
    if (toggle.getAttribute('aria-expanded') !== 'true') toggle.click();
  } else if (store.narrowWindow) store.setInspector(false);
  requestAnimationFrame(() => {
    const search = document.querySelector<HTMLInputElement>('.pane [data-page-search], .kb-tree [data-page-search], #listSearch');
    search?.focus();
    search?.select();
  });
}

export const shortcuts = {
  palette: { kbd: '⌘K', label: '命令面板', run: () => store.setPalette(true) },
  create: { kbd: '⌘N', label: '新建会话', run: () => store.newSession() },
  search: { kbd: '⌘F', label: '当前页搜索', run: focusSearch },
  back: { kbd: '⌘[', label: '后退', run: () => store.movePage('back') },
  forward: { kbd: '⌘]', label: '前进', run: () => store.movePage('forward') },
  inspector: { kbd: '⌘I', label: '切换检查器', run: () => store.toggleInspector() },
  tray: { kbd: '⌘⇧T', label: '切换工作动态', run: () => store.toggleTray() },
  theme: { kbd: '⌘⇧L', label: '切换主题', run: () => store.toggleTheme() },
  stop: { kbd: '⌘.', label: '停止当前生成', run: () => store.stop() },
};

export const bindings = [
  ...Object.values(shortcuts),
  ...NAV.flatMap(page => page.kbd ? [{ kbd: page.kbd, label: page.label, run: () => store.setView(page.id) }] : []),
];

export function useShortcuts(): void {
  useEffect(() => {
    function onKeyDown(event: KeyboardEvent) {
      if (store.getSnapshot().bootStage) return;
      if (event.isComposing || event.keyCode === 229 || event.defaultPrevented) return;
      if (document.querySelector('[aria-modal="true"]')) return;
      if (event.key === 'Escape') {
        store.setTray(false);
        return;
      }
      if ((!event.metaKey && !event.ctrlKey) || event.altKey) return;
      const chord = `⌘${event.shiftKey ? '⇧' : ''}${event.key.toUpperCase()}`;
      const binding = bindings.find(item => item.kbd === chord);
      if (!binding) return;
      event.preventDefault();
      if (!event.repeat) binding.run();
    }
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, []);
}
