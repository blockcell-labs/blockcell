import type { ConfirmState } from './store';
import { store } from './store';

type DesktopPrompt = Omit<ConfirmState, 'resolve'> & { id: string };

export async function invokeWithDialog<Result>(command: string, args: Record<string, unknown>): Promise<Result> {
  const { Channel, invoke } = await import('@tauri-apps/api/core');
  let active = true;
  let pending: string | undefined;
  const dialog = new Channel<DesktopPrompt>(async prompt => {
    if (!active) return;
    pending = prompt.id;
    const choice = await store.chooseDialog(prompt);
    if (!active) return;
    try {
      await invoke('answer_dialog', { id: prompt.id, choice });
    } catch (error) {
      if (active) store.toast(`确认未送达：${String(error)}`);
    }
  });
  try {
    return await invoke<Result>(command, { ...args, dialog });
  } finally {
    active = false;
    if (pending && store.getSnapshot().confirm?.id === pending) store.resolveConfirm('cancel');
  }
}
