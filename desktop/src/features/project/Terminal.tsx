import { useLayoutEffect, useRef } from 'react';
import { Terminal } from '@xterm/xterm';
import { FitAddon } from '@xterm/addon-fit';
import '@xterm/xterm/css/xterm.css';
import { store } from '../../lib/store';
import type { ConsoleState, Project } from './model';

export default function TerminalView({ project, slot, state }: { project: Project; slot: number; state: ConsoleState }) {
  const host = useRef<HTMLDivElement>(null);
  const terminal = useRef<Terminal | null>(null);
  const offset = useRef(0);
  const { running, session } = state;
  useLayoutEffect(() => {
    const element = host.current!;
    const view = new Terminal({ fontSize: 12, scrollback: 2500, disableStdin: !running, cursorBlink: running, theme: { background: '#17191e' } });
    const fit = new FitAddon();
    view.loadAddon(fit); view.open(element);
    terminal.current = view; offset.current = 0;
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
  return <div ref={host} className="project-pty" aria-label="交互终端" onKeyDown={event => {
    if (!event.metaKey) event.stopPropagation();
  }} />;
}
