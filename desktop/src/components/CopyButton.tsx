import { useEffect, useRef, useState } from 'react';
import { store } from '../lib/store';
import { Icon, type IconName } from './icons';

export function IconButton({ icon, label, onClick, copied }: {
  icon: IconName; label: string; onClick: () => void; copied?: boolean;
}) {
  return <button type="button" className="icon-btn quick-icon" aria-label={label} data-tip={copied ? '已复制' : label}
    data-copied={copied} onClick={onClick}><Icon name={copied ? 'i-check' : icon} /></button>;
}

export function useCopy() {
  const [copied, show] = useState(false);
  const timer = useRef<number | undefined>(undefined);
  useEffect(() => () => clearTimeout(timer.current), []);
  async function copy(text: string) {
    try {
      await navigator.clipboard.writeText(text);
      clearTimeout(timer.current);
      show(true);
      timer.current = window.setTimeout(() => show(false), 1500);
    } catch { store.toast('无法访问剪贴板，请手动复制'); }
  }
  return { copy, copied };
}

export function CopyButton({ text, label }: { text: string; label: string }) {
  const { copy, copied } = useCopy();
  return <IconButton icon="i-copy" label={label} copied={copied} onClick={() => void copy(text)} />;
}
