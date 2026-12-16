import { useEffect, useState } from 'react';
import { taskBelongsTo } from '../lib/history';
import { useMenuFocus } from '../components/focus';
import { Icon } from '../components/icons';
import { folderLabel, workspaceFile } from '../lib/native-files';
import { store, useApp } from '../lib/store';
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

export function ChatActions() {
  const app = useApp();
  const session = app.sessions.find(item => item.id === app.activeId);
  const [menu, setMenu] = useState(false);
  const menuRef = useMenuFocus(menu, () => setMenu(false));

  const messages = app.messages[app.activeId] ?? [];
  const active = session ? app.tasks.filter(task => task.agentType && !task.terminal && taskBelongsTo(task, session)).length : 0;
  const delegated = messages.at(-1)?.tools?.some(tool => tool.name === 'agent');
  const tracking = active > 0 || (session?.state === 'run' && (delegated || app.inspTab === 'run' && app.inspector));
  useEffect(() => {
    if (!app.live || !session) return;
    const refresh = () => { if (!store.getSnapshot().loads.tasks.loading) store.refresh('tasks'); };
    if (tracking || delegated || (app.inspector && app.inspTab === 'run')) refresh();
    if (!tracking) return;
    const timer = window.setInterval(refresh, 2000);
    return () => window.clearInterval(timer);
  }, [app.live, session?.id, app.agentId, tracking, delegated, app.inspector, app.inspTab]);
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

  return <>
    {!!active && !app.inspector && <button className="team-running" onClick={() => store.setInspTab('run')} title="查看协作任务">协作中 · {active}</button>}
    {store.output.project ? <button className="icon-btn" title="在当前项目中新建会话 ⌘N" aria-label="新建会话" onClick={() => store.newSession()}>
      <Icon name="i-plus" />
    </button> : <button className="icon-btn" title={folderLabel} aria-label={folderLabel} onClick={() => void workspaceFile(app.agentId, '.', 'open_directory')}>
      <Icon name="i-folder" />
    </button>}
    <button
      className={`icon-btn${app.inspector ? ' on' : ''}`}
      title="切换右侧面板 ⌘I" aria-label="切换右侧面板"
      aria-expanded={app.inspector}
      onClick={() => store.toggleInspector()}
    >
      <Icon name="i-sidebar" />
      {app.approvals > 0 && <span className="badge">{app.approvals}</span>}
    </button>
    <div style={{ position: 'relative' }}>
      <button
        className={`icon-btn${menu ? ' on' : ''}`}
        title="更多"
        aria-label="会话操作"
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
          {store.output.project && <button role="menuitem" onClick={() => { setMenu(false); void workspaceFile(app.agentId, '.', 'open_directory'); }}>
            <Icon name="i-folder" />打开默认工作区
          </button>}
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
            disabled={emptyThread}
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
  </>;
}
