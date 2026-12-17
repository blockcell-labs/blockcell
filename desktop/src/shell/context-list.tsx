import { useContext, useEffect, useMemo, useRef, useState } from 'react';
import { SessionLayout } from './project-layout';
import { useMenuFocus } from '../components/focus';
import { Icon } from '../components/icons';
import { store, useApp } from '../lib/store';
import { listModel } from '../lib/view-meta';
import { desktopSession, readAgents, matchesHistory, taskBelongsTo } from '../lib/history';
import { approvalsOf } from '../lib/approval';
import type { SessionSummary, ViewId } from '../lib/types';
import { isTauri } from '../lib/tauri';
import { navigateProject, useRecentProjects } from '../features/project/navigator';
import { RecentProjects, SessionSignal, projectMatches, useCollapsed } from './recent-projects';

const PLACEHOLDER: Record<ViewId, string> = {
  chat: '搜索会话或已加载内容',
  tasks: '搜索任务',
  dashboard: '搜索智能体',
  evolution: '搜索提案',
  skills: '搜索技能',
  memory: '搜索记忆',
  files: '搜索当前目录',
  cron: '搜索任务',
  about: '搜索章节',
  settings: '搜索设置分组',
};

export function ContextList() {
  const app = useApp();
  const layout = useContext(SessionLayout);
  const query = app.pageQuery;
  const [menu, setMenu] = useState<{ id: string; x: number; y: number } | null>(null);
  const [editing, setEditing] = useState<{ id: string; value: string } | null>(null);
  const [agentMenu, setAgentMenu] = useState(false);
  const editRef = useRef<HTMLInputElement>(null);
  const agents = useMemo(() => readAgents(app.config), [app.config]);
  const agent = agents.find((a) => a.id === app.agentId) ?? agents[0];

  const isChat = app.view === 'chat';
  const canNavigate = isChat && isTauri() && /Mac/.test(navigator.platform);
  const recent = useRecentProjects(canNavigate);
  const [collapsed, toggleSessions] = useCollapsed('sessions');
  const showSessions = !canNavigate || !collapsed || !!query.trim();
  const model = isChat ? null : listModel(app.view, app);
  const mainSearch = app.view === 'skills' || app.view === 'memory';
  const filterGroups = ['dashboard', 'settings', 'about', 'files'].includes(app.view);
  const rows = (model?.rows ?? []).filter(row => !filterGroups || store.matchesPageQuery(row.name, row.meta));
  const { groups, sessions } = useMemo(() => {
    const term = query.trim().toLowerCase();
    const groups = new Map<string, SessionSummary[]>();
    const sessions: SessionSummary[] = [];
    const byId = new Map(recent.items.map(item => [item.id, item]));
    for (const session of app.sessions) {
      const project = canNavigate ? byId.get(store.projectId(session) ?? '') : undefined;
      if (term && isChat && !session.title.toLowerCase().includes(term) &&
          !(project && projectMatches(project, term)) && !matchesHistory(app.messages[session.id], term)) continue;
      const approval = app.approvals && app.messages[session.id]?.some(msg => approvalsOf(msg).some(item => !item.resolution));
      const related = app.tasks.filter(task => taskBelongsTo(task, session));
      const row = { ...session };
      if (approval) row.state = 'wait';
      else if (related.some(task => task.state === 'run' || task.state === 'wait')) row.state = 'run';
      else if (related.some(task => task.unread && task.state === 'fail')) row.notice = 'failed';
      else if (related.some(task => task.unread)) row.notice ??= 'unread';
      if (!project) sessions.push(row);
      else {
        if (!groups.has(project.id)) groups.set(project.id, []);
        groups.get(project.id)!.push(row);
      }
    }
    for (const group of groups.values()) group.sort((left, right) =>
      (right.updatedAt ?? Number.MAX_SAFE_INTEGER) - (left.updatedAt ?? Number.MAX_SAFE_INTEGER));
    return { groups, sessions };
  }, [canNavigate, recent.items, app.sessions, app.tasks, app.approvals, app.agentId, app.activeId, store.output.project, query, isChat, app.messages]);
  const sessionsLoad = app.loads.sessions;

  useEffect(() => {
    if (editing) editRef.current?.select();
  }, [editing]);

  const sessionMenuRef = useMenuFocus(!!menu, () => setMenu(null));
  const agentMenuRef = useMenuFocus(agentMenu, () => setAgentMenu(false));

  function sessionRow(s: SessionSummary, project?: string) {
    const renaming = editing?.id === s.id;
    return (
      <button
        key={s.id}
        aria-current={app.activeId === s.id || undefined}
        className={`sess${app.activeId === s.id ? ' active' : ''}`}
        onClick={() => {
          if (renaming) return;
          if (project) void navigateProject(project, s.id).then(ok => { if (ok) layout?.dismiss(); });
          else { layout?.dismiss(); store.selectSession(s.id); }
        }}
        onDoubleClick={() => setEditing({ id: s.id, value: s.title })}
        onKeyDown={(e) => {
          if (renaming || (e.key !== 'ContextMenu' && !(e.shiftKey && e.key === 'F10'))) return;
          e.preventDefault();
          const rect = e.currentTarget.getBoundingClientRect();
          setMenu({ id: s.id, x: rect.left + 20, y: rect.bottom });
        }}
        onContextMenu={(e) => {
          e.preventDefault();
          e.stopPropagation();
          e.currentTarget.focus();
          setMenu({ id: s.id, x: e.clientX, y: e.clientY });
        }}
        title={project ? s.title : '双击改名，右键更多操作'}
      >
        <SessionSignal session={s} />
        <span className="s-txt">
          {renaming ? (
            <input
              ref={editRef}
              className="rename-input"
              value={editing.value}
              onClick={(e) => e.stopPropagation()}
              onChange={(e) => setEditing({ id: s.id, value: e.target.value })}
              onBlur={commitRename}
              onKeyDown={(e) => {
                if (e.key === 'Enter') {
                  e.preventDefault();
                  commitRename();
                }
                if (e.key === 'Escape') {
                  e.preventDefault();
                  setEditing(null);
                }
              }}
            />
          ) : (
            <b>{s.title}</b>
          )}
          {!project && <span>
            {s.state === 'wait' ? '等我处理 · ' : s.state === 'run' ? '运行中 · ' : ''}
            {!desktopSession(s) && `${s.channel}${s.accountId ? ` / ${s.accountId}` : ''} · `}{s.preview}
          </span>}
        </span>
        <span className="time">{s.time}</span>
      </button>
    );
  }

  function commitRename(): void {
    if (!editing) return;
    const value = editing.value.trim();
    const id = editing.id;
    setEditing(null);
    if (value) void store.renameSession(id, value);
  }

  return (
    <aside className="list" id="session-list" aria-label="上下文列表">
      {layout?.enabled && <div className="session-controls">
        <b>项目与会话</b>
        {layout.canPin && <button className="icon-btn" aria-label={layout.pinned ? '取消固定最近会话' : '固定最近会话'}
          title={layout.pinned ? '取消固定' : '固定到左侧'} aria-pressed={layout.pinned} onClick={() => layout.pin(!layout.pinned)}><Icon name="i-pin" /></button>}
        <button className="icon-btn" aria-label="收起最近会话" onClick={layout.toggle}><Icon name="i-x" /></button>
      </div>}
      <div className="list-head">
        <button
          className={`agent-switch${agentMenu ? ' open' : ''}`}
          aria-haspopup="listbox"
          aria-expanded={agentMenu}
          onClick={(e) => {
            e.stopPropagation();
            e.currentTarget.focus();
            setAgentMenu((v) => !v);
          }}
          title={agents.length > 1 ? '切换智能体' : '只有一个智能体；在设置里加 agents.list 后这里可选'}
        >
          <span className="cell">
            <Icon name="i-cell" />
          </span>
          <span className="txt">
            <b>{agent?.name ?? app.agentId}</b>
            <span>{app.gatewayKind === 'mock' ? '演示数据' : app.conn === 'ready' ? '已连接网关' : '网关未连接'}</span>
          </span>
          <Icon name="i-chev-d" className="ico chev" />
        </button>

        {agentMenu && (
          <div
            className="ctx-menu agent-menu"
            role="listbox"
            aria-label="选择智能体"
            tabIndex={-1}
            ref={agentMenuRef}
            onClick={(e) => e.stopPropagation()}
            onMouseDown={(e) => e.stopPropagation()}
          >
            {agents.map((item) => (
              <button
                key={item.id}
                role="option"
                aria-selected={item.id === app.agentId}
                className={item.id === app.agentId ? 'on' : ''}
                onClick={() => {
                  setAgentMenu(false);
                  store.setAgent(item.id);
                }}
              >
                <Icon name={item.id === app.agentId ? 'i-check' : 'i-cell'} />
                <span style={{ flex: 1, minWidth: 0, overflow: 'hidden', textOverflow: 'ellipsis' }}>
                  {item.name}
                </span>
                {item.model && (
                  <span style={{ color: 'var(--fg-3)', fontSize: 9.5, fontFamily: 'var(--mono)' }}>
                    {item.model}
                  </span>
                )}
              </button>
            ))}
            {app.gatewayKind === 'mock' && (
              <div className="agent-menu-hint">演示模式只有 default；连上网关后按 agents.list 列出</div>
            )}
          </div>
        )}

        {!mainSearch && <label className="search">
          <Icon name="i-search" />
          <input
            id="listSearch"
            type="search"
            value={query}
            placeholder={canNavigate ? '搜索项目或会话' : PLACEHOLDER[app.view]}
            onChange={(e) => store.setPageQuery(e.target.value)}
          />
          <span className="kbd">⌘F</span>
        </label>}

        {isChat && (
          <button className="new-session" onClick={() => { layout?.dismiss(); store.newSession(); }}>
            <Icon name="i-plus" />
            {layout?.enabled ? '新建项目会话' : '新建会话'}
            <span className="kbd" style={{ background: 'transparent', border: 0, color: '#fff9' }}>
              ⌘N
            </span>
          </button>
        )}
      </div>

      {canNavigate && <RecentProjects items={recent.items} error={recent.error} groups={groups} sessionRow={sessionRow} />}
      <div className="list-label">
        {canNavigate ? <button className="nav-group" id="listLabel" aria-expanded={showSessions} disabled={!!query.trim()} onClick={toggleSessions}>
          <Icon name={showSessions ? 'i-chev-d' : 'i-chev-r'} />最近会话</button> :
          <span id="listLabel">{isChat ? '最近会话' : (model?.label ?? '')}</span>}
        <span style={{ fontFamily: 'var(--mono)', fontSize: 9.5 }}>
          {isChat ? sessions.length : rows.length}
        </span>
      </div>

      <div className="list-scroll" id="ctxList" hidden={!showSessions}>
        {isChat && app.live && sessionsLoad.loading && app.sessions.length === 0 && (
          <div style={{ padding: '8px 9px', display: 'flex', flexDirection: 'column', gap: 7 }}>
            {[0, 1, 2, 3, 4].map((i) => (
              <div className="sk" key={i} style={{ height: 34 }} />
            ))}
          </div>
        )}

        {isChat && sessions.map(session => sessionRow(session))}

        {!isChat &&
          rows.map((row, i) => {
            const active = (model?.active ?? 'all') === row.id;
            return (
              <button
                key={row.id}
                className={`sess${active ? ' active' : ''}`}
                onClick={() => {
                  // 文件页的列表是目录索引，点了直接进目录；其它页写回筛选条件
                  if (app.view === 'files') {
                    const target = row.id === 'root' ? '.' : row.id.replace(/^dir-/, '');
                    void store.openDir(target);
                    return;
                  }
                  if (model?.filters) store.setFilter(app.view, row.id);
                  else store.toast(`${row.name}：见页面内对应分组`);
                }}
              >
                <span className="ci">
                  <Icon name={row.icon} />
                </span>
                <span className="s-txt">
                  <b>{row.name}</b>
                  <span>{row.meta}</span>
                </span>
                {row.count !== undefined && i > 0 && <span className="time">{row.count}</span>}
              </button>
            );
          })}


        {isChat && sessions.length === 0 && !sessionsLoad.loading && (
          <div className="p-empty">
            {query ? '没有匹配的会话' : groups.size ? '暂无普通会话' : app.live ? '还没有会话，发一条消息就会新建' : '没有会话'}
          </div>
        )}

        {!isChat && rows.length === 0 && (
          <div className="p-empty">{query ? '没有匹配项' : '这一页还没有可列出的条目'}</div>
        )}
      </div>

      {menu && (
        <div
          className="ctx-menu"
          role="menu"
          aria-label="会话菜单"
          tabIndex={-1}
          ref={sessionMenuRef}
          style={{ left: Math.min(menu.x, window.innerWidth - 160), top: Math.min(menu.y, window.innerHeight - 100) }}
          onClick={(e) => e.stopPropagation()}
        >
          <button
            role="menuitem"
            onClick={() => {
              const target = app.sessions.find((s) => s.id === menu.id);
              setMenu(null);
              if (target) setEditing({ id: target.id, value: target.title });
            }}
          >
            <Icon name="i-doc" /> 重命名
          </button>
          <button
            role="menuitem"
            className="danger"
            onClick={() => {
              const id = menu.id;
              setMenu(null);
              void store.deleteSession(id);
            }}
          >
            <Icon name="i-x" /> 删除会话
          </button>
        </div>
      )}

      {/*
        用量统计网关没有接口，真实模式下整块不显示 —— 留一个恒为 — 的进度条
        只会让人以为坏了。演示模式才摆示例值。
      */}
      {!store.isLive && (
        <div className="list-foot">
          <div className="usage">
            <div className="u-row">
              <span>本周 token</span>
              <b>412K / 2M</b>
            </div>
            <div className="bar">
              <i style={{ width: '21%' }} />
            </div>
          </div>
        </div>
      )}
    </aside>
  );
}
