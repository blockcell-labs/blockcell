import { useLayoutEffect, useRef, useState } from 'react';
import { Terminal } from '@xterm/xterm';
import { FitAddon } from '@xterm/addon-fit';
import '@xterm/xterm/css/xterm.css';
import { store } from '../../lib/store';
import { copyText } from '../../lib/clipboard';
import { Popup, type Point } from '../../components/context-menu';
import type { ConsoleState, Project } from './model';

export default function TerminalView({ project, slot, state }: { project: Project; slot: number; state: ConsoleState }) {
  const host = useRef<HTMLDivElement>(null);
  const terminal = useRef<Terminal | null>(null);
  const [menu, show] = useState<{ point: Point; view: Terminal; text: string }>();
  const offset = useRef(0);
  const { running, session } = state;
  useLayoutEffect(() => {
    const element = host.current!;
    const view = new Terminal({ fontSize: 12, scrollback: 2500, disableStdin: !running, cursorBlink: running, theme: { background: '#17191e' } });
    const fit = new FitAddon();
    view.loadAddon(fit); view.open(element);
    terminal.current = view; offset.current = 0;
    show(undefined);
    let active = true;
    let queue = Promise.resolve();
    view.onData(text => {
      if (!running || !element.contains(document.activeElement)) return;
      queue = queue.then(async () => {
        if (active) await project.call('input', session, { slot, text });
      }).catch(reason => { if (active) store.toast(String(reason)); });
    });
    const resize = () => {
      if (!active || !element.clientWidth || !element.clientHeight) return;
      fit.fit();
      if (running) void project.call('resize', session, { slot, text: JSON.stringify([view.cols, view.rows]) }).catch(() => undefined);
    };
    const observer = new ResizeObserver(resize);
    observer.observe(element); resize();
    if (running) view.focus();
    return () => { active = false; observer.disconnect(); view.dispose(); terminal.current = null; };
  }, [project, slot, session, running]);
  useLayoutEffect(() => {
    const view = terminal.current;
    if (!view || state.end <= offset.current) return;
    const bytes = atob(state.bytes);
    const start = state.end - bytes.length;
    if (offset.current < start) view.reset();
    view.write(Uint8Array.from(bytes.slice(Math.max(0, offset.current - start)), char => char.charCodeAt(0)));
    offset.current = state.end;
  }, [state]);
  async function paste(view: Terminal) {
    try {
      const text = await navigator.clipboard.readText();
      if (!text || terminal.current !== view || !running) return;
      if (/[\r\n]/.test(text) && !await store.confirmDialog({
        title: '粘贴多行内容到终端？', body: '剪贴板包含换行符，可能会立即执行命令。请确认内容可信。', confirmLabel: '粘贴', danger: true,
      })) return;
      if (terminal.current !== view || store.output.project !== project) return;
      view.focus();
      view.paste(text);
    } catch { store.toast('粘贴失败，请检查剪贴板权限'); }
  }
  return <><div ref={host} className="project-pty" aria-label="交互终端" onContextMenuCapture={event => {
    event.preventDefault(); event.stopPropagation();
    const view = terminal.current;
    if (view) show({point: {x:event.clientX, y:event.clientY}, view, text:view.getSelection()});
  }} onKeyDown={event => {
    if (!event.metaKey) event.stopPropagation();
  }} />
  {menu && <Popup label="终端操作" point={menu.point} close={() => show(undefined)} items={[
    ['复制', () => void copyText(menu.text, '终端选区'), !menu.text],
    ['粘贴', () => void paste(menu.view), !running],
    ['全选', () => { menu.view.focus(); menu.view.selectAll(); }],
    ['清屏', () => { menu.view.clear(); menu.view.focus(); }],
  ]} />}</>;
}
