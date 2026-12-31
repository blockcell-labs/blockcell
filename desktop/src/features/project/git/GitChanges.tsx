import { useLayoutEffect, useRef, useState, type MouseEvent, type ReactNode } from 'react';
import { gitBadge, type Change } from '../model';
import { Popup, pathAction, type Point } from '../Workbench';
import type { Git, Compare } from './controller';

type Menu = { point: Point; file: Change; type: string; label: string };

function tree(rows: Change[], prefix: string, render: (file: Change) => ReactNode): ReactNode {
  const folders = new Map<string, Change[]>();
  const files: Change[] = [];
  for (const file of rows) {
    const end = file.path.indexOf('/', prefix.length);
    if (end < 0) { files.push(file); continue; }
    const folder = file.path.slice(0, end + 1);
    if (!folders.has(folder)) folders.set(folder, []);
    folders.get(folder)!.push(file);
  }
  return <>{[...folders].map(([folder, children]) => <details key={folder} open className="git-folder">
    <summary title={folder}>{folder.slice(prefix.length, -1)} <small>{children.length}</small></summary>
    {tree(children, folder, render)}
  </details>)}{files.map(render)}</>;
}

function Empty({ git }: { git: Git }) {
  const { remote, sync, project, busy, run } = git;
  const stale = project.gitFailed.has(git.key);
  return <div className="git-empty">{project.dirty ? '编辑器有未保存的修改' : '✓ 工作区没有更改'}
    {remote?.url && git.ready && <>
      {stale && <small>远端更新失败，以下为上次记录</small>}
      {sync.diverged ? <small>本地领先 {remote.ahead} 个，远端领先 {remote.behind} 个提交</small>
        : git.publish ? <small>{git.missing ? '远端没有此分支，可发布当前分支' : '尚无跟踪记录，请先获取或发布分支'}</small>
        : sync.synced ? <small>{stale || !project.gitFetched.has(git.key) ? '与本地跟踪记录一致' : '与远端已同步'}</small>
        : remote.ahead ? <><small>{remote.ahead} 个提交等待推送</small><button disabled={busy || !git.canPush} onClick={() => run('push')}>推送至 {git.target}</button></>
        : remote.behind ? <><small>远端有 {remote.behind} 个新提交</small><button disabled={busy || !git.clean || !!project.gitFetching} onClick={() => run('pull')}>快进拉取</button></>
        : <small>尚未获取远端状态</small>}
    </>}
  </div>;
}

export function GitChanges({ git, open, compare }: { git: Git; open: (path: string) => void; compare: Compare }) {
  const { files, groups, conflicts, stage, busy, project } = git;
  const [selection, select] = useState<{ type: string; anchor: string; paths: string[] }>({ type: '', anchor: '', paths: [] });
  const [menu, show] = useState<Menu>();
  const list = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => { if (list.current) list.current.scrollTop = project.gitScroll; }, [project]);
  const query = project.gitFilter.trim().toLowerCase();
  const matches = (file: Change) => file.path.toLowerCase().includes(query);
  function preview(type: string, label: string, path: string) {
    compare(type === 'new' ? 'new_diff' : type, path, `${label} · ${path}`);
  }
  function choose(event: MouseEvent, type: string, label: string, rows: Change[], path: string) {
    const same = selection.type === type;
    const index = rows.findIndex(file => file.path === path);
    const anchor = same ? rows.findIndex(file => file.path === selection.anchor) : -1;
    if (event.shiftKey && anchor >= 0) {
      select({ ...selection, paths: rows.slice(Math.min(index, anchor), Math.max(index, anchor) + 1).map(file => file.path) });
    } else if (event.metaKey || event.ctrlKey) {
      const previous = same ? selection.paths : [];
      select({ type, anchor: path, paths: previous.includes(path) ? previous.filter(item => item !== path) : [...previous, path] });
    } else {
      select({ type, anchor: path, paths: [path] });
      preview(type, label, path);
    }
  }
  const additions = groups.slice(1).flatMap(group => group.files).filter(matches);
  return <div className="git-scroll git-files" ref={list} onScroll={event => { project.gitScroll = event.currentTarget.scrollTop; }}>
    {!!conflicts.length && <><h4 className="git-warning">待解决冲突 · {conflicts.length}</h4>
      {conflicts.map(file => <div key={file.path} className="git-row"><button onClick={() => open(file.path)}><em data-status="!">!</em><span>{file.path}</span></button>
        {['UU','AA'].includes(file.code) ? <button disabled={busy} onClick={() => stage([file], true)}>标记已解决</button> : <small>外部处理</small>}</div>)}
    </>}
    {project.dirty && <small>有未保存草稿，暂存前请先保存。</small>}
    {!files.length && <Empty git={git} />}
    {!!files.length && <div className="git-row git-all">
      <button title="切换目录树和列表" aria-pressed={project.gitFolders} onClick={() => { project.gitFolders = !project.gitFolders; project.persistFiles(); }}>{project.gitFolders ? '列表' : '目录树'}</button>
      {(files.length > 4 || project.gitFilter) && <input type="search" aria-label="筛选更改文件" placeholder="筛选" value={project.gitFilter} onChange={event => { project.gitFilter = event.target.value; project.update(); }} />}
      {!!additions.length && <button disabled={busy} onClick={() => stage(additions, true)}>{query ? '暂存匹配' : '全部暂存'} · {additions.length}</button>}
    </div>}
    {query && files.length > 0 && !files.some(matches) && <small>没有匹配的文件</small>}
    {groups.map(({ type, label, files: group }) => {
      const rows = group.filter(matches);
      if (!rows.length) return null;
      const add = type !== 'staged';
      const selected = selection.type === type ? rows.filter(file => selection.paths.includes(file.path)) : [];
      const action = add ? '暂存' : '取消暂存';
      const render = (file: Change) => {
          const path = file.path, pos = path.lastIndexOf('/');
          const stats = git.stats[type]?.[path];
          const badge = add ? gitBadge(file.code) : file.code[0];
          return <div key={path} className="git-row git-file" data-selected={selected.includes(file) || project.activeDiff === `${label} · ${path}`} onContextMenu={event => {
            event.preventDefault(); show({ file, type, label, point: { x: event.clientX, y: event.clientY } });
          }}>
            <button title={path} onClick={event => choose(event, type, label, rows, path)} onDoubleClick={() => { if (badge !== 'D') open(path); }}>
              <em data-status={badge}>{badge}</em><span>{path.slice(pos + 1)} {!project.gitFolders && pos > 0 && <small>{path.slice(0, pos)}</small>}</span>
              {stats && <small><b>+{stats[0]}</b> −{stats[1]}</small>}
            </button>
            <button disabled={busy} aria-label={`${action} ${path}`} title={action} onClick={() => stage([file], add)}>{add ? '＋' : '−'}</button>
          </div>;
      };
      return <details key={type} open={!project.gitCollapsed.has(type)} onToggle={event => {
        if (event.currentTarget.open) project.gitCollapsed.delete(type); else project.gitCollapsed.add(type);
      }}>
        <summary>{label} <small>{rows.length}</small><button title={`全部${action}`} aria-label={`${label}：全部${action}`} disabled={busy}
          onClick={event => { event.preventDefault(); void stage(rows, add); }}>{add ? '＋' : '−'}</button></summary>
        {selected.length > 1 && <><button disabled={busy} onClick={() => stage(selected, add)}>{action}选中项 · {selected.length}</button>
          {type === 'working' && <button disabled={busy || project.dirty} onClick={() => git.discard(selected)}>放弃选中修改…</button>}</>}
        {project.gitFolders ? tree(rows, '', render) : rows.map(render)}
      </details>;
    })}
    {menu && <Popup point={menu.point} close={() => show(undefined)} items={[
      ['打开文件', () => open(menu.file.path), menu.file.code.includes('D')],
      ['查看差异', () => preview(menu.type, menu.label, menu.file.path)],
      [menu.type === 'staged' ? '取消暂存' : '暂存', () => stage([menu.file], menu.type !== 'staged'), busy],
      menu.type === 'working' && ['放弃未暂存修改…', () => git.discard([menu.file]), busy || project.dirty, true],
      ['复制相对路径', () => pathAction(project, menu.file.path, 'relative')],
      ['在 Finder 中显示', () => pathAction(project, menu.file.path, 'reveal')],
    ]} />}
  </div>;
}
