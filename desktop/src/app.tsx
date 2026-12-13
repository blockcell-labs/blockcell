import { useEffect, useLayoutEffect } from 'react';
import { IconSprite } from './components/icons';
import { TitleBar } from './shell/titlebar';
import { Rail } from './shell/rail';
import { ContextList } from './shell/context-list';
import { Workspace } from './shell/workspace';
import { Inspector } from './shell/inspector';
import { StatusBar } from './shell/statusbar';
import { CommandPalette } from './shell/palette';
import { Toast, Tray } from './shell/tray';
import { ConfirmHost, RouteProgress } from './components/ui';
import { useShortcuts } from './shell/use-shortcuts';
import { store, useApp } from './lib/store';
import { onTauriEvent } from './lib/tauri';
import { visibleInterval } from './lib/visibility';

export function App() {
  const app = useApp();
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
          <div className={`body${app.inspector ? '' : ' no-insp'}`}>
            <Rail />
            <ContextList key={app.agentId} />
            <Workspace />
            {app.inspector && <Inspector />}
          </div>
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
