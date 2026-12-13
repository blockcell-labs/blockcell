import { useMenuFocus } from '../components/focus';
import { useEffect, useRef, useState } from 'react';
import { Icon } from '../components/icons';
import { Composer, type ComposerHandle } from '../components/composer';
import { RunElapsed } from '../components/run-elapsed';
import { Busy, Empty, LoadError } from '../components/ui';
import { store, useApp } from '../lib/store';
import { VIEW_TITLES } from '../lib/nav';
import { viewSubtitle } from '../lib/view-meta';
import { ChatView } from '../views/chat';
import { EmptyView } from '../views/empty';
import { TasksView } from '../views/tasks';
import { DashboardView } from '../views/dashboard';
import { EvolutionView } from '../views/evolution';
import { SkillsView } from '../views/skills';
import { MemoryView } from '../views/memory';
import { FilesView } from '../views/files';
import { CronView } from '../views/cron';
import { AboutView } from '../views/about';
import { SettingsView } from '../views/settings';
import type { ChatMessage } from '../lib/types';

/** 会话导出成 Markdown：只写用户能看懂的部分，工具入参与结果不搬 */
function toMarkdown(title: string, messages: ChatMessage[]): string {
  const lines = [`# ${title}`, '', `> 导出时间：${new Date().toLocaleString()}`, ''];
  for (const msg of messages) {
    const who = msg.role === 'user' ? '我' : msg.role === 'assistant' ? '助手' : msg.role;
    lines.push(`## ${who}${msg.time ? ` · ${msg.time}` : ''}`, '');
    if (msg.text) lines.push(msg.text, '');
    if (msg.tools?.length) {
      lines.push(`_调用工具：${msg.tools.map((t) => t.name).join('、')}_`, '');
    }
    if (msg.artifact) lines.push(`_产出：${msg.artifact.name}（${msg.artifact.meta}）_`, '');
  }
  return lines.join('\n');
}

function download(name: string, text: string): void {
  const url = URL.createObjectURL(new Blob([text], { type: 'text/markdown;charset=utf-8' }));
  const a = document.createElement('a');
  a.href = url;
  a.download = name;
  document.body.appendChild(a);
  a.click();
  a.remove();
  window.setTimeout(() => URL.revokeObjectURL(url), 4000);
}

function PaneHead() {
  const app = useApp();
  const session = app.sessions.find((s) => s.id === app.activeId);
  const isChat = app.view === 'chat';
  const title = VIEW_TITLES[app.view];
  const sub = viewSubtitle(app.view, app);
  const waiting = (app.messages[app.activeId] ?? []).some((m) => m.approval && !m.approval.resolution);
  const [menu, setMenu] = useState(false);
  const menuRef = useMenuFocus(menu, () => setMenu(false));

  const messages = app.messages[app.activeId] ?? [];
  const emptyThread = app.activeId === 'new' || messages.length === 0;
  let lastReply: ChatMessage | undefined;
  if (menu) {
    for (let index = messages.length - 1; index >= 0; index--) {
      if (messages[index].role === 'assistant' && messages[index].text) {
        lastReply = messages[index];
        break;
      }
    }
  }

  return (
    <div className="pane-head">
      <div className="t">
        <h1>
          <span className="pane-title" title={isChat ? session?.title : title}>{isChat ? (session?.title ?? '新会话') : title}</span>
          {isChat && app.running && (
            <span className="pill run">
              <span className="live" />
              运行中
            </span>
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

      <div className="pane-actions">
        <button className="icon-btn" title="搜索 ⌘K" onClick={() => store.setPalette(true)}>
          <Icon name="i-search" />
        </button>
        <button
          className="icon-btn"
          title="打开工作区文件"
          onClick={() => {
            // 桌面端没有 Finder 集成，就跳到文件页的工作区根目录 —— 真的能点到东西
            store.setView('files');
            void store.openDir('.');
          }}
        >
          <Icon name="i-folder" />
        </button>
        <button
          className={`icon-btn${app.inspector ? ' on' : ''}`}
          title="检查器 ⌘I"
          aria-expanded={app.inspector}
          onClick={() => store.toggleInspector()}
        >
          <Icon name="i-eye" />
          {app.approvals > 0 && <span className="badge">{app.approvals}</span>}
        </button>
        <div style={{ position: 'relative' }}>
          <button
            className={`icon-btn${menu ? ' on' : ''}`}
            title="更多"
            aria-haspopup="menu"
            aria-expanded={menu}
            onClick={(e) => {
              e.stopPropagation();
              e.currentTarget.focus();
              setMenu((v) => !v);
            }}
          >
            <Icon name="i-more" />
          </button>
          {menu && (
            <div className="ctx-menu pane-menu" role="menu" aria-label="会话操作" tabIndex={-1} ref={menuRef} onClick={(e) => e.stopPropagation()}>
              <button
                role="menuitem"
                disabled={emptyThread}
                onClick={() => {
                  setMenu(false);
                  const raw = (session?.title ?? '会话').replace(/[/\\:*?"<>|]/g, '-');
                  // 会话名常以「。」结尾，直接拼 .md 会变成「…。.md」
                  const name = `${raw.replace(/[。．.、\s]+$/, '') || '会话'}.md`;
                  download(name, toMarkdown(session?.title ?? '会话', messages));
                  store.toast('已导出当前会话');
                }}
              >
                <Icon name="i-doc" /> 导出为 Markdown
              </button>
              <button
                role="menuitem"
                disabled={!lastReply}
                onClick={() => {
                  setMenu(false);
                  void navigator.clipboard
                    .writeText(lastReply?.text ?? '')
                    .then(() => store.toast('已复制最后一条回复'))
                    .catch(() => store.toast('复制失败：系统不允许写剪贴板'));
                }}
              >
                <Icon name="i-clip" /> 复制最后一条回复
              </button>
              <button
                role="menuitem"
                disabled={!isChat || emptyThread}
                className="danger"
                onClick={() => {
                  setMenu(false);
                  void store.deleteSession(app.activeId);
                }}
              >
                <Icon name="i-x" /> 删除这个会话
              </button>
            </div>
          )}
        </div>
      </div>
    </div>
  );
}

function Body({ onTemplate }: { onTemplate: (text: string) => void }) {
  const app = useApp();
  switch (app.view) {
    case 'chat': {
      const messages = app.messages[app.activeId];
      if (app.activeId === 'new') return <EmptyView onTemplate={onTemplate} />;
      if (!messages) {
        return app.threadError ? (
          <LoadError message={app.threadError} retryLabel="重新读取历史" onRetry={() => store.selectSession(app.activeId)} />
        ) : <div className="p-empty"><Busy label="正在读取会话历史…" /></div>;
      }
      if (!messages.length) return <Empty icon="i-cell" title="这条会话还没有消息" hint="在下方输入内容开始对话" />;
      return <ChatView key={app.activeId} messages={messages} />;
    }
    case 'tasks':
      return <TasksView />;
    case 'dashboard':
      return <DashboardView />;
    case 'evolution':
      return <EvolutionView />;
    case 'skills':
      return <SkillsView />;
    case 'memory':
      return <MemoryView key={app.agentId} />;
    case 'files':
      return <FilesView />;
    case 'cron':
      return <CronView key={app.agentId} />;
    case 'about':
      return <AboutView />;
    case 'settings':
      return <SettingsView />;
  }
}

export function Workspace() {
  const app = useApp();
  const composer = useRef<ComposerHandle>(null);
  useEffect(() => {
    if (app.newSessionSeq) composer.current?.focus();
  }, [app.newSessionSeq]);
  return (
    <main className="pane">
      <PaneHead />
      <div className="pane-body">
        <Body key={app.agentId} onTemplate={text => composer.current?.append(text)} />
      </div>
      {app.view === 'chat' && (store.historyOnly ? (
        <div className="p-empty">其他渠道的会话仅供查阅。 <button className="btn" onClick={() => store.newSession()}>新建桌面会话</button></div>
      ) : <Composer ref={composer} key={JSON.stringify([app.agentId, app.activeId])} />)}
    </main>
  );
}
