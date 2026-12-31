/**
 * 桌面壳（Tauri）事件桥。
 *
 * 只在真正的 Tauri 窗口里生效；用浏览器 + `?gw=` 调试时全部是 no-op，
 * 所以调用方不用到处判平台。
 *
 * 用官方 `@tauri-apps/api` 的 event 模块（动态 import，浏览器里不会真去加载），
 * 不手搓 `window.__TAURI_INTERNALS__` —— 那套内部协议没有稳定性保证。
 */

import type { ThemeMode } from './types';

export function isTauri(): boolean {
  return typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;
}

export async function syncWindowTheme(theme: ThemeMode, persist: boolean): Promise<void> {
  if (!isTauri()) return;
  try {
    const { invoke } = await import('@tauri-apps/api/core');
    await invoke('sync_window_theme', { theme, persist });
  } catch (error) {
    console.warn('无法同步桌面窗口主题', error);
  }
}

export type WakeKey = 'off' | 'optionSpace' | 'optionShiftSpace';
export type DesktopChange = { key: 'shortcut'; value: WakeKey } |
  { key: 'autostart' | 'background' | 'notifications' | 'cronNotifications'; value: boolean };
export interface DesktopSettings {
  shortcut: WakeKey;
  shortcutActive: boolean;
  notifications: boolean;
  cronNotifications?: boolean;
  autostart: boolean | null;
  background: boolean;
  tray: boolean;
}

export async function desktopSettings(change: DesktopChange | null = null): Promise<DesktopSettings> {
  if (!isTauri()) throw new Error('仅原生桌面窗口支持系统设置');
  const { invoke } = await import('@tauri-apps/api/core');
  return invoke<DesktopSettings>('desktop_settings', { change });
}

export function watchActivity(store: typeof import('./store').store): () => void {
  if (!isTauri()) return () => {};
  let disposed = false;
  let previous = '';
  let busy = false;
  async function sync() {
    if (busy || disposed) return;
    const activity = store.desktopActivity;
    const signature = JSON.stringify(activity);
    if (signature === previous) return;
    previous = signature;
    busy = true;
    try {
      const { invoke } = await import('@tauri-apps/api/core');
      if (!disposed) await invoke('sync_activity', { activity });
    } catch (error) {
      if (!disposed) store.toast(`桌面提醒不可用：${String(error)}`);
    } finally {
      busy = false;
      if (!disposed) void sync();
    }
  }
  const unsubscribe = store.subscribe(() => void sync());
  void sync();
  return () => { disposed = true; unsubscribe(); };
}

/**
 * 订阅一个来自 Rust 侧的事件，返回取消订阅的函数。
 * 不在 Tauri 里时返回一个空函数，调用方可以直接在 useEffect 里 return 它。
 */
export function onTauriEvent<T>(
  name: string,
  handler: (payload: T) => void,
): () => void {
  if (!isTauri()) return () => {};
  let unlisten: (() => void) | null = null;
  let disposed = false;

  void import('@tauri-apps/api/event')
    .then(({ listen }) => listen<T>(name, (event) => handler(event.payload)))
    .then((off) => {
      // 订阅是异步建立的：组件可能已经卸载了，这时立刻退订，避免泄漏
      if (disposed) off();
      else unlisten = off;
    })
    .catch(() => {
      // 事件桥不可用时静默降级：界面其余功能不依赖它
    });

  return () => {
    disposed = true;
    unlisten?.();
    unlisten = null;
  };
}
