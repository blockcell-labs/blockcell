import { lazy, Suspense, useEffect, useLayoutEffect, useMemo, useRef } from 'react';
import { collectArtifacts } from './lib/artifacts';
import { IconSprite } from './components/icons';
import { Tooltip } from './components/Tooltip';
import { MessageComposer, type ComposerHandle } from './components/composer';
import { TitleBar } from './shell/titlebar';
import { Rail } from './shell/rail';
import { ContextList } from './shell/context-list';
import { SessionLayout, useSessionLayout } from './shell/project-layout';
import { Workspace } from './shell/workspace';
import { StatusBar } from './shell/statusbar';
import { CommandPalette } from './shell/palette';
import { Toast, Tray } from './shell/tray';
import { ConfirmHost, RouteProgress } from './components/ui';
import { useShortcuts } from './shell/use-shortcuts';
import { store, useApp } from './lib/store';
import { onTauriEvent } from './lib/tauri';
import { visibleInterval } from './lib/visibility';

const Inspector = lazy(() => import('./shell/inspector').then(module => ({ default: module.Inspector })));

export function App() {
  const app = useApp();
  const composer = useRef<ComposerHandle>(null);
  const showInspector = app.view === 'chat' && app.inspector;
  const scope = JSON.stringify([app.agentId, app.activeId, store.output.project?.info.id]);
  const layout = useSessionLayout(app.view === 'chat' && !!store.output.project, scope);
  const bodyClass = ['body', !showInspector && 'no-insp', layout.enabled && 'project-mode',
    layout.pinned ? 'sessions-pinned' : layout.open && 'sessions-open'].filter(Boolean).join(' ');
  const previous = useRef('');
  const messages = app.view === 'chat' ? app.messages[app.activeId] : undefined;
  const projectRoot = store.output.project?.root;
  const files = useMemo(() => collectArtifacts(messages ?? [], projectRoot), [messages, projectRoot]);
  useLayoutEffect(() => {
    if (app.view === 'chat') store.syncArtifacts(files, previous.current !== scope);
    previous.current = app.view === 'chat' ? scope : '';
  }, [scope, files, app.view]);
  useShortcuts();

  const watchTasks = app.live && app.conn === 'ready' &&
    (app.view === 'tasks' || app.tasks.some(task => task.state === 'run' || task.state === 'wait'));
  useEffect(() => {
    if (!watchTasks) return;
    return visibleInterval(() => {
      const current = store.getSnapshot();
      if (current.conn === 'ready' && current.agentId === app.agentId && !current.loads.tasks.loading) store.refresh('tasks');
    }, 5000);
  }, [watchTasks, app.agentId]);

  useLayoutEffect(() => {
    document.documentElement.dataset.theme = app.theme;
    document.documentElement.dataset.density = app.density;
    document.documentElement.dataset.chatSize = app.chatSize;
  }, [app.theme, app.density, app.chatSize]);

  // 系统托盘菜单里的事件（Rust 侧 emit），浏览器里是 no-op
  useEffect(() => {
    const offStop = onTauriEvent('tray://stop-loaded-tasks', () => void store.stopLoadedTasks());
    return () => offStop();
  }, []);

  return (
    <>
      <IconSprite />
      <Tooltip />
      <div className="app">
        <RouteProgress />
        <TitleBar />
        {/*
          网关没能启动时**不渲染正文**：正文里躺着的是演示数据（假会话、假记忆），
          只盖一层遮罩也会留在 DOM 里，让人有机会看到不属于自己的东西。
        */}
        {app.bootError ? (
          <BootError message={app.bootError} />
        ) : app.gatewayKind === 'ws' && !app.live ? (
          <div className="boot-error" role="status">正在连接网关…</div>
        ) : (
          <SessionLayout.Provider value={layout}>
            <div className={bodyClass}>
              <Rail />
              <ContextList key={app.agentId} />
              <MessageComposer.Provider value={store.historyOnly ? null : composer}>
                <Workspace composer={composer} />
                {showInspector && <Suspense fallback={<aside className="insp" aria-busy="true" />}><Inspector key={scope} files={files} /></Suspense>}
              </MessageComposer.Provider>
            </div>
          </SessionLayout.Provider>
        )}
        <StatusBar />
      </div>
      <CommandPalette />
      <Tray />
      <Toast />
      <ConfirmHost />
    </>
  );
}

function BootError({ message }: { message: string }) {
  return (
    <div className="boot-error" role="alert">
      <div className="be-card">
        <div className="be-title">网关没能启动</div>
        <p className="be-msg">{message}</p>
        <ul className="be-tips">
          <li>请检查网关配置和可执行文件是否可用。</li>
          <li>重试会重新检查服务，必要时桌面端会启动新的网关进程。</li>
        </ul>
        <button className="btn primary" onClick={() => void store.retryGateway()}>
          重试连接
        </button>
      </div>
    </div>
  );
}
