import { lazy, Suspense, useEffect, useState } from 'react';
import { Icon } from '../../components/icons';
import { store } from '../../lib/store';
import type { ConsoleState, Project } from './model';

const TerminalView = lazy(() => import('./Terminal'));

export default function Console({ project, max, maximize }: { project: Project; max: boolean; maximize: () => void }) {
  const { slot, terminals, shellPending } = project;
  const full = terminals.every(item => item.running);
  return <section className="project-console" aria-label="项目终端面板">
    <div className="project-tools dock-head">
      <div role="tablist" aria-label="Shell 会话">
        {terminals.map((item, index) => item.running && <button key={index} role="tab" aria-selected={slot === index}
          onClick={() => { project.slot = index; project.update(); }}>zsh{index > 0 && ` · ${index + 1}`}</button>)}
      </div>
      <button aria-label="关闭当前终端" title="关闭当前终端并停止进程" disabled={shellPending}
        onClick={() => project.closeShell(slot).catch(reason => store.toast(String(reason)))}><Icon name="i-x" /></button>
      <button aria-label="新建终端" title={full ? '最多同时打开 4 个终端' : '新建终端'} disabled={shellPending || full}
        onClick={() => project.openShell(true).catch(reason => store.toast(String(reason)))}><Icon name="i-plus" /></button>
      <span />
      <button aria-label={max ? '还原终端' : '放大终端'} onClick={maximize}><Icon name={max ? 'i-restore' : 'i-expand'} /></button>
      <button aria-label="收起终端" title="收起终端，保留会话" onClick={() => { project.consoleOpen = false; if (max) maximize(); project.update(); }}><Icon name="i-chev-d" /></button>
    </div>
    <Session key={slot} project={project} slot={slot} />
  </section>;
}

function Session({ project, slot }: { project: Project; slot: number }) {
  const [state, set] = useState<ConsoleState>();
  const [error, fail] = useState('');
  useEffect(() => {
    const terminal = project.terminals[slot];
    const generation = terminal.generation;
    let active = true;
    let cursor: string | undefined;
    let timer: ReturnType<typeof setTimeout>;
    async function read() {
      try {
        const next = await project.call<ConsoleState | null>('console', '', { slot, base: cursor });
        if (!active || generation !== terminal.generation) return;
        if (next && !next.running) {
          project.shellExited(slot);
          if (!project.busy && !project.running) void project.synchronize();
          return;
        }
        if (next) { cursor = `${next.session}:${next.end}`; set(next); }
        timer = setTimeout(read, next ? 70 : 100);
      } catch (reason) { if (active) fail(String(reason)); }
    }
    void read();
    return () => { active = false; clearTimeout(timer); };
  }, [project, slot]);
  if (error || !state) return <pre>{error || '正在打开终端…'}</pre>;
  return <Suspense fallback={<pre>正在打开终端…</pre>}><TerminalView project={project} slot={slot} state={state} /></Suspense>;
}
