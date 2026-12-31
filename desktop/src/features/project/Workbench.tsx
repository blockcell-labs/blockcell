export { Popup, type Point, type Action } from '../../components/context-menu';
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
