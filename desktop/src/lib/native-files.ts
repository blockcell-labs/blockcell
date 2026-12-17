import { store } from './store';
import { isTauri } from './tauri';
import { copyText } from './clipboard';

export const finder = navigator.platform.includes('Mac') ? 'Finder' : '文件管理器';
export const folderLabel = isTauri() ? `在 ${finder} 中打开文件夹` : '在应用内浏览目录';

export async function workspaceFile(agent: string, path: string, operation: 'open_directory' | 'reveal_file' | 'copy_path' | 'open_document') {
  if (agent !== store.getSnapshot().agentId) return;
  if (!isTauri()) {
    if (operation === 'open_document') return;
    if (operation === 'copy_path') return copyText(path, '工作区相对路径');
    store.setView('files');
    await store.openDir(path);
    return;
  }
  try {
    const { invoke } = await import('@tauri-apps/api/core');
    const result = await invoke<string>('workspace_file', { agent, path, operation });
    if (operation === 'copy_path' && agent === store.getSnapshot().agentId) await copyText(result, '路径');
  } catch (error) {
    store.toast(String(error));
  }
}
