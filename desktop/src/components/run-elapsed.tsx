import { memo, useSyncExternalStore } from 'react';
import { visibleInterval } from '../lib/visibility';

const listeners = new Set<() => void>();
let stop: (() => void) | undefined;
let now = Date.now();

function subscribe(notify: () => void) {
  listeners.add(notify);
  if (!stop) {
    now = Date.now();
    stop = visibleInterval(() => {
      now = Date.now();
      listeners.forEach(listener => listener());
    }, 1000);
  }
  return () => {
    listeners.delete(notify);
    if (!listeners.size) {
      stop?.();
      stop = undefined;
    }
  };
}

export const RunElapsed = memo(function RunElapsed({ since, waitingSince }: { since: number; waitingSince?: number }) {
  const time = useSyncExternalStore(subscribe, () => now);
  const seconds = Math.max(0, Math.floor((time - since) / 1000));
  const elapsed = seconds < 60 ? `已运行 ${seconds} 秒` : `已运行 ${Math.floor(seconds / 60)} 分 ${seconds % 60} 秒`;
  return waitingSince && time - waitingSince >= 10000 ? `等待模型响应 · ${elapsed}` : elapsed;
});
