import { store } from './store';

export async function copyText(text: string, label: string) {
  try {
    await navigator.clipboard.writeText(text);
    store.toast(`${label}已复制`);
  } catch {
    store.toast('复制失败，请检查剪贴板权限');
  }
}
