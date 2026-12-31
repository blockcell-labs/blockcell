import { useContext, useEffect, useRef, useState, type ReactNode } from 'react';
import { Icon } from '../components/icons';
import { Popup, type Point } from '../features/project/Workbench';
import { navigateProject, recentAction, refreshProjects, type RecentAction, type RecentProject } from '../features/project/navigator';
import { copyText } from '../lib/clipboard';
import { store, useApp } from '../lib/store';
import type { SessionSummary } from '../lib/types';
import { SessionLayout } from './project-layout';
import { projectMatches } from '../features/project/sessions';

export function useCollapsed(group: string) {
  const key = `sidebar.collapsed.${group}`;
  const [collapsed, set] = useState(() => {
    try { return localStorage.getItem(key) === 'true'; } catch { return false; }
  });
  return [collapsed, () => {
    set(!collapsed);
    try { localStorage.setItem(key, String(!collapsed)); } catch { return; }
  }] as const;
}

const expansionKey = 'sidebar.expandedProjects';

const signals = { wait: '等待授权', run: '正在执行', failed: '执行失败', unread: '已完成，尚未查看' };

function signalOf(session: SessionSummary) {
  return session.state === 'done' ? session.notice : session.state;
}

export function SessionSignal({ session }: { session: SessionSummary }) {
  const signal = signalOf(session);
  if (!signal) return null;
  return <span className={`st ${signal}`} role="img" aria-label={signals[signal]} data-tip={signals[signal]}>{signal === 'failed' ? '!' : null}</span>;
}

function readExpanded(): Set<string> {
  try {
    const ids = JSON.parse(localStorage.getItem(expansionKey) ?? '[]');
    if (Array.isArray(ids)) return new Set(ids.filter(id => typeof id === 'string'));
  } catch { return new Set(); }
  return new Set();
}

function toggleId(previous: Set<string>, id: string) {
  const next = new Set(previous);
  if (!next.delete(id)) next.add(id);
  return next;
}

export function RecentProjects({ items, groups, unlisted, error, sessionRow }: {
  items: RecentProject[]; groups: Map<string, SessionSummary[]>; error?: string;
  unlisted: SessionSummary[];
  sessionRow: (session: SessionSummary, project?: string) => ReactNode;
}) {
  const app = useApp();
  const layout = useContext(SessionLayout);
  const current = store.output.project?.info.recentId;
  const query = app.pageQuery.trim().toLowerCase();
  const [collapsed, toggle] = useCollapsed('projects');
  const [more, showMore] = useState(false);
  const [expanded, expand] = useState(readExpanded);
  const [foldedResults, foldResults] = useState(new Set<string>());
  const [all, showAll] = useState(new Set<string>());
  const [menu, popup] = useState<{ item: RecentProject; point: Point }>();
  const [editing, edit] = useState<string>();
  const [paths, setPaths] = useState(new Map<string, string>());
  const list = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (current) expand(previous => previous.has(current) ? previous : new Set(previous).add(current));
  }, [current, app.activeId]);
  useEffect(() => {
    try { localStorage.setItem(expansionKey, JSON.stringify([...expanded])); } catch { return; }
  }, [expanded]);
  useEffect(() => { foldResults(new Set()); }, [query]);
  useEffect(() => {
    if (!layout?.open) popup(undefined);
  }, [layout?.open]);
  useEffect(() => {
    if (!current || query || !layout?.open) return;
    const active = list.current?.querySelector('.project-threads [aria-current=true]') ?? list.current?.querySelector('.project-link.current');
    active?.scrollIntoView({ block: 'nearest' });
  }, [current, app.activeId, query, layout?.open, items]);
  const matching = query ? items.filter(item => projectMatches(item, query) || groups.has(item.id)) : items;
  const visible = more || query ? matching : matching.slice(0, 5);
  if (!more && !query && current && !visible.some(item => item.id === current)) {
    const active = items.find(item => item.id === current);
    if (active) visible.splice(4, 1, active);
  }
  const open = !!query || !collapsed;
  async function go(id?: string, session?: string) {
    if (await navigateProject(id, session)) layout?.dismiss();
  }
  async function action(id: string, operation: RecentAction, value?: string) {
    try {
      const path = await recentAction(id, operation, value);
      if (path) await copyText(path, '项目路径');
      if (operation === 'remove') {
        expand(previous => { const next = new Set(previous); next.delete(id); return next; });
        store.toast('已移除快捷入口，文件和会话均保留');
      }
    } catch (reason) { store.toast(String(reason)); }
  }
  function lookup(id: string) {
    if (!paths.has(id)) void recentAction(id, 'location').then(path => {
      if (path) setPaths(previous => new Map(previous).set(id, path));
    }).catch(() => undefined);
  }
  function reveal(id: string) {
    store.setPageQuery('');
    if (collapsed) toggle();
    if (items.findIndex(item => item.id === id) >= 5) showMore(true);
    expand(previous => new Set(previous).add(id));
    showAll(previous => new Set(previous).add(id));
  }
  return <section className="recent-projects" aria-label="最近项目">
    <div className="list-label">
      <button className="nav-group" aria-expanded={open} disabled={!!query} onClick={toggle}>
        <Icon name={open ? 'i-chev-d' : 'i-chev-r'} />最近项目</button>
      <button className="icon-btn" data-tip="打开项目文件夹" aria-label="打开项目文件夹" onClick={() => void go()}><Icon name="i-folder" /></button>
    </div>
    {open && <div className="recent-project-list" ref={list}>
      {error && <button className="history-more" title={error} onClick={() => void refreshProjects()}>项目读取失败，重试</button>}
      {!matching.length && !error && !(query && unlisted.length) && (query ? <small>没有匹配的项目</small> :
        <button className="history-more" onClick={() => void go()}>＋ 打开项目文件夹…</button>)}
      {visible.map(item => {
        const name = item.alias || item.name;
        const sessions = groups.get(item.id) ?? [];
        const selected = current === item.id;
        const unfolded = query ? !foldedResults.has(item.id) : expanded.has(item.id);
        const full = all.has(item.id);
        const threads = full || query ? sessions : sessions.slice(0, 5);
        const active = selected && sessions.find(session => session.id === app.activeId);
        if (active && !threads.includes(active)) threads.splice(4, 1, active);
        const hidden = !unfolded ? sessions : threads === sessions ? [] : sessions.filter(session => !threads.includes(session));
        const status = hidden.find(session => session.state === 'wait') ?? hidden.find(session => session.notice === 'failed') ??
          hidden.find(session => session.state === 'run') ?? hidden.find(session => session.notice === 'unread');
        return <div key={item.id}>
          <div className={`project-link${selected ? ' current' : ''}`} onContextMenu={event => {
            if (editing) return;
            event.preventDefault(); event.stopPropagation();
            popup({ item, point: { x: event.clientX, y: event.clientY } });
          }}>
            {editing === item.id ? <input autoFocus aria-label="项目显示名称" maxLength={64} className="rename-input"
              defaultValue={name} onFocus={event => event.currentTarget.select()} onBlur={() => edit(undefined)}
              onKeyDown={event => {
                if (event.nativeEvent.isComposing) return;
                if (event.key === 'Enter') { void action(item.id, 'rename', event.currentTarget.value.trim()); edit(undefined); }
                if (event.key === 'Escape') { event.preventDefault(); edit(undefined); }
              }} /> : <button className="project-name" aria-expanded={unfolded} aria-label={`${unfolded ? '收起' : '展开'}项目 ${name}`}
              onPointerEnter={() => lookup(item.id)} onFocus={() => lookup(item.id)} title={paths.get(item.id) || item.name}
              onClick={() => (query ? foldResults : expand)(previous => toggleId(previous, item.id))}>
              <Icon name={unfolded ? 'i-chev-d' : 'i-chev-r'} />
              <Icon name={unfolded ? 'i-folder-open' : 'i-folder'} /><span>{name}</span>
              {item.pinned && <Icon name="i-pin" />}{status && <SessionSignal session={status} />}
            </button>}
            <button className="project-shortcut" aria-label={`在 ${name} 新建会话`} data-tip="新建项目会话" onClick={() => void go(item.id, 'new')}><Icon name="i-plus" /></button>
            <button className="project-shortcut" aria-label={`管理项目 ${name}`} aria-haspopup="menu" data-tip="更多操作" onClick={event => {
              const rect = event.currentTarget.getBoundingClientRect();
              popup({ item, point: { x: rect.left, y: rect.bottom } });
            }}><Icon name="i-more" /></button>
          </div>
          {unfolded && <div className="project-threads">
            {!sessions.length && (app.loads.sessions.loading ? <small>正在读取会话…</small> :
              <button className="history-more" onClick={() => void go(item.id, 'new')}>＋ 新建会话</button>)}
            {threads.map(session => sessionRow(session, item.id))}
            {!query && sessions.length > 5 && <button className="history-more" onClick={() => showAll(previous => toggleId(previous, item.id))}>{full ? '收起会话' : `查看更多会话 (${sessions.length}) ›`}</button>}
          </div>}
        </div>;
      })}
      {!query && items.length > 5 && <button className="history-more" onClick={() => showMore(!more)}>{more ? '收起项目' : `查看更多项目 (${items.length}) ›`}</button>}
      {(query || error) && unlisted.length > 0 && <div className="project-threads">
        <small title="重新打开原文件夹可恢复项目入口">其他项目会话</small>
        {unlisted.map(session => sessionRow(session))}
      </div>}
    </div>}
    {menu && <Popup point={menu.point} close={() => popup(undefined)} items={[
      ['打开项目', () => void go(menu.item.id)],
      ['新建项目会话', () => void go(menu.item.id, 'new')],
      ['查看全部会话', () => reveal(menu.item.id)],
      [menu.item.pinned ? '取消置顶' : '置顶项目', () => void action(menu.item.id, menu.item.pinned ? 'unpin' : 'pin')],
      ['修改显示名称', () => edit(menu.item.id)],
      ['在 Finder 中打开', () => void action(menu.item.id, 'reveal')],
      ['复制项目路径', () => void action(menu.item.id, 'location')],
      ['从最近项目移除', () => void action(menu.item.id, 'remove'), false, true],
    ]} />}
  </section>;
}
