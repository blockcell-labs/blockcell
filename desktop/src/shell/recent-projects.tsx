import { useContext, useEffect, useRef, useState } from 'react';
import { Icon } from '../components/icons';
import { Popup, type Point } from '../features/project/Workbench';
import { navigateProject, recentAction, refreshProjects, type RecentAction, type RecentProject } from '../features/project/navigator';
import { copyText } from '../lib/clipboard';
import { store, useApp } from '../lib/store';
import type { SessionSummary } from '../lib/types';
import { SessionLayout } from './project-layout';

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

export function projectMatches(item: RecentProject, query: string) {
  return [item.name, item.alias].some(value => value?.toLowerCase().includes(query));
}

export function RecentProjects({ items, groups, error }: {
  items: RecentProject[]; groups: Map<string, SessionSummary[]>; error?: string;
}) {
  const app = useApp();
  const layout = useContext(SessionLayout);
  const current = store.output.project?.info.recentId;
  const query = app.pageQuery.trim().toLowerCase();
  const [collapsed, toggle] = useCollapsed('projects');
  const [more, showMore] = useState(false);
  const [expanded, expand] = useState(current);
  const [all, showAll] = useState(false);
  const [menu, popup] = useState<{ item: RecentProject; point: Point }>();
  const [editing, edit] = useState<string>();
  const [paths, setPaths] = useState(new Map<string, string>());
  const list = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (layout?.open && current) { expand(current); showAll(false); }
    if (!layout?.open) popup(undefined);
  }, [current, layout?.open]);
  useEffect(() => {
    if (expanded && !query) list.current?.querySelector('[aria-expanded=true]')?.scrollIntoView({ block: 'nearest' });
  }, [expanded, query, layout?.open]);
  const matching = query ? items.filter(item => projectMatches(item, query)) : items;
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
      if (operation === 'remove') store.toast('已移除快捷入口，文件和会话均保留');
    } catch (reason) { store.toast(String(reason)); }
  }
  function lookup(id: string) {
    if (!paths.has(id)) void recentAction(id, 'location').then(path => {
      if (path) setPaths(previous => new Map(previous).set(id, path));
    }).catch(() => undefined);
  }
  function reveal(id: string, full = false) {
    expand(id); showAll(full);
  }
  return <section className="recent-projects" aria-label="最近项目">
    <div className="list-label">
      <button className="nav-group" aria-expanded={open} disabled={!!query} onClick={toggle}>
        <Icon name={open ? 'i-chev-d' : 'i-chev-r'} />最近项目</button>
      <button className="icon-btn" data-tip="打开项目文件夹" aria-label="打开项目文件夹" onClick={() => void go()}><Icon name="i-folder" /></button>
    </div>
    {open && <div className="recent-project-list" ref={list}>
      {error && <button className="history-more" title={error} onClick={() => void refreshProjects()}>项目读取失败，重试</button>}
      {!matching.length && !error && (query ? <small>没有匹配的项目</small> :
        <button className="history-more" onClick={() => void go()}>＋ 打开项目文件夹…</button>)}
      {visible.map(item => {
        const name = item.alias || item.name;
        const sessions = groups.get(item.id) ?? [];
        const status = sessions.some(session => session.state === 'wait') ? '待审批' : sessions.some(session => session.state === 'run') ? '运行中' : '';
        const selected = current === item.id;
        const unfolded = expanded === item.id && !query;
        return <div key={item.id}>
          <div className={`project-link${selected ? ' current' : ''}`} onContextMenu={event => {
            if (editing) return;
            event.preventDefault(); event.stopPropagation();
            popup({ item, point: { x: event.clientX, y: event.clientY } });
          }}>
            <button aria-label={`展开项目 ${name}`} aria-expanded={unfolded} onClick={() => {
              if (query) store.setPageQuery('');
              if (unfolded) expand(undefined); else reveal(item.id);
            }}><Icon name={unfolded ? 'i-chev-d' : 'i-chev-r'} /></button>
            {editing === item.id ? <input autoFocus aria-label="项目显示名称" maxLength={64} className="rename-input"
              defaultValue={name} onFocus={event => event.currentTarget.select()} onBlur={() => edit(undefined)}
              onKeyDown={event => {
                if (event.nativeEvent.isComposing) return;
                if (event.key === 'Enter') { void action(item.id, 'rename', event.currentTarget.value.trim()); edit(undefined); }
                if (event.key === 'Escape') { event.preventDefault(); edit(undefined); }
              }} /> : <button className="project-name" aria-current={selected || undefined} aria-label={`返回项目 ${name}`}
              onPointerEnter={() => lookup(item.id)} onFocus={() => lookup(item.id)} title={paths.get(item.id) || item.name}
              onClick={() => void go(item.id)}>
              <Icon name={selected ? 'i-folder-open' : 'i-folder'} /><span>{name}</span>
              {item.pinned && <Icon name="i-pin" />}{status && <small className={status === '待审批' ? 'waiting' : ''}>{status}</small>}
            </button>}
            <button className="project-shortcut" aria-label={`在 ${name} 新建会话`} data-tip="新建项目会话" onClick={() => void go(item.id, 'new')}><Icon name="i-plus" /></button>
            <button className="project-shortcut" aria-label={`管理项目 ${name}`} aria-haspopup="menu" data-tip="更多操作" onClick={event => {
              const rect = event.currentTarget.getBoundingClientRect();
              popup({ item, point: { x: rect.left, y: rect.bottom } });
            }}><Icon name="i-more" /></button>
          </div>
          {unfolded && <div className="project-threads">
            {!sessions.length && <small>{app.loads.sessions.loading ? '正在读取会话…' : '暂无项目会话'}</small>}
            {sessions.slice(0, all ? sessions.length : 3).map(session => <button key={session.id} title={session.title}
              aria-current={session.id === app.activeId || undefined} onClick={() => void go(item.id, session.id)}>{session.title}</button>)}
            {sessions.length > 3 && <button className="history-more" onClick={() => showAll(!all)}>{all ? '收起' : `查看全部 ${sessions.length} 个会话 ›`}</button>}
          </div>}
        </div>;
      })}
      {!query && items.length > 5 && <button className="history-more" onClick={() => showMore(!more)}>{more ? '收起项目' : `查看更多项目 (${items.length}) ›`}</button>}
    </div>}
    {menu && <Popup point={menu.point} close={() => popup(undefined)} items={[
      ['新建项目会话', () => void go(menu.item.id, 'new')],
      ['查看全部会话', () => { store.setPageQuery(''); reveal(menu.item.id, true); }],
      [menu.item.pinned ? '取消置顶' : '置顶项目', () => void action(menu.item.id, menu.item.pinned ? 'unpin' : 'pin')],
      ['修改显示名称', () => edit(menu.item.id)],
      ['在 Finder 中打开', () => void action(menu.item.id, 'reveal')],
      ['复制项目路径', () => void action(menu.item.id, 'location')],
      ['从最近项目移除', () => void action(menu.item.id, 'remove')],
    ]} />}
  </section>;
}
