import { ActionSlot } from '../components/page-actions';
import { ChatActions } from './chat-actions';
import { SessionToggle } from './project-layout';
import { lazy, Suspense, useEffect, useState } from 'react';
import { Icon } from '../components/icons';
import { Composer, type ComposerHandle } from '../components/composer';
import { RunElapsed } from '../components/run-elapsed';
import { Busy, Empty, LoadError, PageLoading } from '../components/ui';
import { store, useApp } from '../lib/store';
import { VIEW_TITLES } from '../lib/nav';
import { viewSubtitle } from '../lib/view-meta';
import { ChatView } from '../views/chat';
import { EmptyView } from '../views/empty';
import { TasksView } from '../views/tasks';
import { MemoryView } from '../views/memory';
import { CronView } from '../views/cron';
import { AboutView } from '../views/about';
import { SettingsView } from '../views/settings';
import { builtins } from '../plugins/registry';
import { BuiltinView } from '../plugins/builtin-view';
import { PluginWorkspace } from '../plugins/surface';
import { pluginSection, sectionTitles } from '../plugins/catalog-model';

const FilesView = lazy(() => import('../views/files'));
const PluginCenter = lazy(() => import('../plugins/center'));

function PaneHead({ slot }: { slot: (node: HTMLDivElement | null) => void }) {
  const app = useApp();
  const session = app.sessions.find((s) => s.id === app.activeId);
  const isChat = app.view === 'chat';
  const title = app.view === 'plugins' ? sectionTitles[pluginSection(app.filters.plugins)] : VIEW_TITLES[app.view];
  const sub = viewSubtitle(app.view, app);
  const waiting = (app.messages[app.activeId] ?? []).some((m) => m.approval && !m.approval.resolution);
  return (
    <div className="pane-head">
      <SessionToggle />
      <div className="t">
        <h1>
          <span className="pane-title" title={isChat ? session?.title : title}>{isChat ? (session?.title ?? '新会话') : title}</span>
          {isChat && app.running && !waiting && (
            <button className="run-status" data-tip="查看运行详情" onClick={() => {
              store.output.runTarget = app.messages[app.activeId]?.at(-1)?.id;
              store.setInspTab('run');
            }}>
              <span aria-hidden="true" />正在处理
            </button>
          )}
          {isChat && waiting && (
            <span className="pill wait">
              <Icon name="i-shield" />
              等待授权
            </span>
          )}
        </h1>
        <div className="sub">
          {isChat ? (
            <>
              <span>{app.agentId}</span>
              <span className="sep" />
              {store.historyOnly ? <span>{[session?.channel, session?.accountId, '仅供查阅'].filter(Boolean).join(' · ')}</span> :
                <span>{app.runSince !== null ? <RunElapsed since={app.runSince} /> : session?.time || '新会话'}</span>}
            </>
          ) : (
            <span>{sub}</span>
          )}
        </div>
      </div>

      <div className="pane-actions" ref={slot}>
        {isChat && <ChatActions key={app.activeId} />}
      </div>
    </div>
  );
}

function Body({ onTemplate }: { onTemplate: (text: string) => void }) {
  const app = useApp();
  const plugin = builtins.find(item => item.view === app.view);
  if (plugin) return <BuiltinView key={plugin.id} plugin={plugin} />;
  switch (app.view) {
    case 'chat': {
      const messages = app.messages[app.activeId] ?? (app.remoteTurn ? [] : undefined);
      if (app.activeId === 'new') return <EmptyView onTemplate={onTemplate} />;
      if (!messages) {
        return app.threadError ? (
          <LoadError message={app.threadError} retryLabel="重新读取历史" onRetry={() => store.selectSession(app.activeId)} />
        ) : <div className="p-empty"><Busy label="正在读取会话历史…" /></div>;
      }
      if (!messages.length && !app.remoteTurn) return <Empty icon="i-cell" title="这条会话还没有消息" hint="在下方输入内容开始对话" />;
      return <>
        {messages[0]?.preview && (app.threadError
          ? <button className="btn" onClick={()=>store.selectSession(app.activeId)}>较早记录加载失败，点击重试</button>
          : <Busy label="正在建立历史索引，可继续发送…" />)}
        <ChatView key={JSON.stringify([app.agentId,app.activeId,!!messages[0]?.preview])} messages={messages} remote={app.remoteTurn} session={app.sessions.find(item=>item.id===app.activeId)} projectRoot={store.output.project?.root} compact={!!store.output.project && app.inspector && app.inspTab === 'project'} />
      </>;
    }
    case 'tasks':
      return <TasksView />;
    case 'plugins':
      if (app.pluginWorkspace) return <PluginWorkspace key={app.pluginWorkspace.ticket} {...app.pluginWorkspace} />;
      return <Suspense fallback={<PageLoading label={VIEW_TITLES.plugins} />}><PluginCenter /></Suspense>;
    case 'memory':
      return <MemoryView key={app.agentId} />;
    case 'files':
      return <Suspense fallback={<PageLoading label={VIEW_TITLES.files} />}><FilesView /></Suspense>;
    case 'cron':
      return <CronView key={app.agentId} />;
    case 'about':
      return <AboutView />;
    case 'settings':
      return <SettingsView />;
  }
}

export function Workspace({ composer }: { composer: React.RefObject<ComposerHandle | null> }) {
  const app = useApp();
  const [slot, setSlot] = useState<HTMLDivElement | null>(null);
  useEffect(() => {
    if (app.newSessionSeq) composer.current?.focus();
  }, [app.newSessionSeq]);
  return (
    <main className="pane">
      {!app.pluginWorkspace && <PaneHead slot={setSlot} />}
      <div className="pane-body">
        <ActionSlot.Provider value={slot}>
          <Body key={app.agentId} onTemplate={text => composer.current?.append(text)} />
        </ActionSlot.Provider>
      </div>
      {app.view === 'chat' && (store.historyOnly ? (
        <div className="p-empty">其他渠道的会话仅供查阅。 <button className="btn" onClick={() => store.newSession()}>新建桌面会话</button></div>
      ) : <Composer ref={composer} key={JSON.stringify([app.agentId, app.activeId, app.activeId === 'new' && app.newSessionSeq])} />)}
    </main>
  );
}
