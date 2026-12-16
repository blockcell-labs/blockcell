import { useLayoutEffect, useRef } from 'react';
import { createPortal } from 'react-dom';
import { Icon } from '../../components/icons';
import { store } from '../../lib/store';
import type { Project } from './model';

const types: Record<string, [string, string]> = {
  ts: ['TS','blue'], tsx: ['⚛','blue'], jsx: ['⚛','blue'], js: ['JS','amber'], py: ['Py','blue'],
  rs: ['Rs','rust'], go: ['Go','green'], html: ['<>','rust'], css: ['#','blue'], json: ['{}','amber'],
  md: ['M↓','blue'], sh: ['$_','green'], toml: ['T','rust'], vue: ['V','green'], java: ['J','rust'],
};

export function FileIcon({ path }: { path: string }) {
  const ext = path.split('.').pop()!.toLowerCase();
  if (!Object.hasOwn(types, ext)) return <Icon name={/^(png|jpe?g|gif|webp|svg|ico)$/.test(ext) ? 'i-img' : 'i-file'} />;
  const [text, color] = types[ext];
  return <b aria-hidden="true" className="file-kind" style={{ color: `var(--${color})` }}>{text}</b>;
}

export async function pathAction(project: Project, path: string, action: 'relative' | 'absolute' | 'reveal') {
  try {
    if (action === 'reveal') return await project.call<void>('reveal', path);
    const value = action === 'relative' ? path : await project.call<string>('location', path);
    await navigator.clipboard.writeText(value);
    store.toast('已复制路径');
  } catch (reason) { store.toast(String(reason)); }
}

export type Point = { x: number; y: number };
export type Action = [string, () => void, boolean?] | false | undefined;

export function Popup({ point, items, close }: { point: Point; items: Action[]; close: () => void }) {
  const popup = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const menu = popup.current!;
    const previous = document.activeElement;
    menu.style.left = `${Math.max(6, Math.min(point.x, innerWidth - menu.offsetWidth - 8))}px`;
    menu.style.top = `${Math.max(6, Math.min(point.y, innerHeight - menu.offsetHeight - 8))}px`;
    menu.querySelector<HTMLButtonElement>('button:enabled')?.focus({ preventScroll: true });
    const outside = (event: Event) => { if (!menu.contains(event.target as Node)) close(); };
    document.addEventListener('pointerdown', outside, true);
    document.addEventListener('focusin', outside);
    window.addEventListener('resize', close);
    return () => {
      document.removeEventListener('pointerdown', outside, true);
      document.removeEventListener('focusin', outside);
      window.removeEventListener('resize', close);
      if (menu.contains(document.activeElement) && previous instanceof HTMLElement) previous.focus({preventScroll:true});
    };
  }, [point]);
  return createPortal(<div ref={popup} className="project-options workbench-popup" role="menu" onKeyDown={event => {
    if (event.key === 'Escape' || event.key === 'Tab') { event.stopPropagation(); close(); return; }
    if (!['ArrowUp','ArrowDown'].includes(event.key)) return;
    event.preventDefault();
    const buttons = Array.from(event.currentTarget.querySelectorAll<HTMLButtonElement>('button:enabled'));
    buttons[(buttons.indexOf(document.activeElement as HTMLButtonElement) + (event.key === 'ArrowUp' ? -1 : 1) + buttons.length) % buttons.length]?.focus();
  }}>{items.map(item => item && <button key={item[0]} type="button" role="menuitem" disabled={item[2]} onClick={() => { close(); item[1](); }}>{item[0]}</button>)}</div>, document.body);
}
