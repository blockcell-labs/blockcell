import { lazy, Suspense, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { collectArtifacts } from './lib/artifacts';
import { IconSprite } from './components/icons';
import { Tooltip } from './components/Tooltip';
import { useDesktopMenus } from './components/context-menu';
import { MessageComposer, type ComposerHandle } from './components/composer';
import { TitleBar } from './shell/titlebar';
import { BootScreen } from './shell/boot-screen';
import { Rail } from './shell/rail';
import { PluginSidebar } from './plugins/sidebar';
import { PluginMcpHost } from './plugins/mcp-host';
import { ContextList } from './shell/context-list';
import { SessionLayout, useSessionLayout } from './shell/project-layout';
import { Workspace } from './shell/workspace';
import { TraceProvider } from './shell/trace-data';
import { StatusBar } from './shell/statusbar';
import { CommandPalette } from './shell/palette';
import { Toast, Tray } from './shell/tray';
import { ConfirmHost, PageLoading } from './components/ui';
import { VIEW_TITLES } from './lib/nav';
import { useShortcuts } from './shell/use-shortcuts';
import { store, useApp } from './lib/store';
import { onTauriEvent } from './lib/tauri';
import { visibleInterval } from './lib/visibility';
import { SaveHost } from './shell/knowledge-dialog';
import { ModelSetup } from './views/model-setup';

const Knowledge = lazy(() => import('./shell/knowledge'));
const SkillsTools = lazy(() => import('./views/skills-tools'));

const Inspector = lazy(() => import('./shell/inspector').then(module => ({ default: module.Inspector })));

export function App() {
  const app = useApp();
  const [starting, setStarting] = useState(!!app.bootStage);
  const composer = useRef<ComposerHandle>(null);
  const showInspector = app.view === 'chat' && app.inspector;
  const scope = JSON.stringify([app.agentId, app.activeId, store.output.project?.info.id]);
  const projectMode = app.view === 'chat' && !!store.output.project;
  const layout = useSessionLayout(projectMode ? 'project' : app.view === 'chat' ? 'chat' : null, scope);
  const bodyClass = ['body', !showInspector && 'no-insp', app.view === 'plugins' && 'plugins-mode', projectMode && 'project-mode',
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
  const selectionMenu = useDesktopMenus(`${app.view}:${scope}`, store.historyOnly ? undefined : text => composer.current?.quote(text));

  useEffect(() => {
    if (!starting && !app.bootStage && app.live && app.conn === 'ready' && app.config && !app.configDraft &&
        app.modelSetupOpen === undefined && app.agentId === 'default' && app.health?.needs_model_setup === true) {
      store.openModelSetup();
    }
  }, [starting, app.bootStage, app.live, app.conn, app.config, app.configDraft, app.modelSetupOpen, app.agentId, app.health]);

  useEffect(() => {
    void store.managePackages({ kind: 'sync', paused: app.plugins.safeMode });
  }, [app.plugins.safeMode, app.agentId]);

  useEffect(() => {
    if (app.conn === 'ready') void store.managePackages({ kind: 'list' });
  }, [app.conn]);

  useEffect(() => onTauriEvent('plugin://leave-workspace', () => {
    if (store.getSnapshot().pluginWorkspace) store.setView('plugins');
  }), []);

  useEffect(() => onTauriEvent<[string, number | null]>('plugin://runtime-exit', ([ticket, count]) => {
    store.pluginExited(ticket);
    store.toast(count === 3 ? '插件运行中累计异常退出 3 次，已自动停用。可在插件中心重新启用或回滚。'
      : count ? `插件运行中异常退出（${count}/3），可在插件中心重试。` : '插件运行中异常退出，请检查插件状态。');
    void store.managePackages({ kind: 'list' });
  }), []);

  useEffect(() => {
    if (!app.live || app.conn !== 'ready' || app.health?.conversation_watch !== 1) return;
    return visibleInterval(() => { void store.reconcileConversation(); }, 60000);
  }, [app.live,app.conn,app.health?.conversation_watch]);

  useEffect(() => {
    const markRead = () => store.markActiveSessionRead();
    markRead();
    document.addEventListener('visibilitychange', markRead);
    return () => document.removeEventListener('visibilitychange', markRead);
  }, [app.agentId, app.activeId, app.view]);

  useEffect(() => {
    if (!app.live || app.conn !== 'ready') return;
    const refresh = () => void store.refreshCronInbox();
    if (!document.hidden) refresh();
    return visibleInterval(refresh, 10000);
  }, [app.live, app.conn, app.agentId]);

  const watchTasks = app.live && app.conn === 'ready' &&
    (app.tray || app.view === 'tasks' || app.tasks.some(task => task.state === 'run' || task.state === 'wait'));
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

  if (app.bootStage || starting) return (
    <div className="app boot-shell">
      <IconSprite />
      <header className="titlebar" data-tauri-drag-region="deep" />
      <BootScreen stage={app.bootStage} error={app.bootError} retrying={app.reconnecting} setStarting={setStarting} />
      <Toast />
    </div>
  );

  return (
    <>
      <IconSprite />
      <Tooltip />
      {selectionMenu}
      <div className="app">
        <TitleBar />
        <SessionLayout.Provider value={layout}>
          <div className={bodyClass}>
            <Rail />
            {app.view === 'skills' || app.view === 'knowledge' ? (
              <Suspense fallback={<PageLoading label={VIEW_TITLES[app.view]} />}>
                {app.view === 'skills' ? <SkillsTools /> : <Knowledge key={app.agentId} />}
              </Suspense>
            ) : <>
            {app.view === 'plugins' ? !app.pluginWorkspace && <PluginSidebar /> : <ContextList key={app.agentId} />}
            <MessageComposer.Provider value={store.historyOnly ? null : composer}>
              <TraceProvider>
              <Workspace composer={composer} />
              {showInspector && <Suspense fallback={<aside className="insp" aria-busy="true" />}><Inspector key={scope} files={files} /></Suspense>}
              </TraceProvider>
            </MessageComposer.Provider>
            </>}
          </div>
        </SessionLayout.Provider>
        <StatusBar />
      </div>
      <CommandPalette />
      <Tray />
      <Toast />
      <PluginMcpHost key={app.agentId} />
      {app.modelSetupOpen && app.config && <ModelSetup doc={app.config} saved={app.config} close={() => store.closeModelSetup()} />}
      <ConfirmHost />
      <SaveHost key={app.agentId} />
    </>
  );
}
