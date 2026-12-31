import { useEffect, useRef, useState, type DragEvent } from 'react';
import { Icon } from '../../components/icons';
import { store } from '../../lib/store';
import { gitBadge, isConflict, reference, type Entry, type Project } from './model';
import type { Compare } from './git/controller';
import { FileIcon, Popup, pathAction, type Point } from './Workbench';
import { ReviewFiles } from './review/Review';
import { stats } from './review/model';

type Props = { project: Project; open: (path: string) => void };

type Target = { path: string; folder: boolean };
type Transfer = Target & { copy: boolean };
const dragType = 'application/x-blockcell-project-entry';

function Shortcuts({ project, open }: Props) {
  const [reading, wait] = useState(false);
  async function quoteFiles() {
    wait(true);
    const insert = project.insert;
    try {
      const bundle = await project.contextBundle();
      if (bundle && store.output.project === project && insert === project.insert) insert?.(bundle);
    } catch (reason) { store.toast(String(reason)); }
    finally { wait(false); }
  }
  return <div className="project-shortcuts">
    {!!project.favorites.length && <details><summary>收藏 · {project.favorites.length}</summary>
      {project.favorites.map(path => <div key={path} className="project-row"><button onClick={() => open(path)}><span>{path}</span></button><button aria-label={`取消收藏 ${path}`} onClick={() => project.pin(path)}>×</button></div>)}
    </details>}
    {!!project.recentFiles.length && <details><summary>最近打开 · {project.recentFiles.length}</summary>
      {project.recentFiles.map(path => <button key={path} className="project-record" onClick={() => open(path)}>{path}</button>)}
      <button onClick={() => project.clearRecent()}>清空最近记录</button>
    </details>}
    {!!project.contextFiles.length && <section className="project-context"><b>上下文 · {project.contextFiles.length}/8</b>
      <small>读取磁盘版本，不包含未保存的草稿。请检查后再发送。</small>
      {project.contextFiles.map(path => <div className="project-row" key={path}><button onClick={() => open(path)}><span>{path}</span></button><button aria-label={`移除上下文 ${path}`} onClick={() => project.toggleContext(path)}>×</button></div>)}
      <button disabled={reading || project.busy || project.running} onClick={quoteFiles}>{reading ? '读取中…' : '引用到聊天草稿'}</button>
    </section>}
  </div>;
}

function Context({ project, entries }: { project: Project; entries: Entry[] }) {
  async function quote(path?: string) {
    try {
      const visible = entries.filter(entry => !entry.name.startsWith('.') && !/credentials|secret|id_(rsa|ed25519)|\.(key|pem|p12)$/i.test(entry.name));
      const summary = visible.slice(0, 80).map(entry => JSON.stringify(entry.name + (entry.folder ? '/' : ''))).join('\n');
      const text = path ? reference(path, 1, await project.call<string>('read', path)) :
        reference('项目根目录', 1, summary + (visible.length > 80 ? '\n…' : ''));
      if (store.output.project === project && project.insert) project.insert(text);
    } catch (reason) { store.toast(String(reason)); }
  }
  return <details className="project-context"><summary>引用项目上下文</summary>
    <small>只加入聊天草稿，发送前请检查内容。</small>
    <button onClick={() => quote()}>引用根目录结构</button>
    {entries.filter(entry => !entry.folder && /^(AGENTS|BLOCKCELL|README)\.md$/i.test(entry.name)).map(entry =>
      <button key={entry.name} onClick={() => quote(entry.name)}>引用 {entry.name}</button>)}
  </details>;
}

export function Files({ project, open, compare, split }: Props & { compare: Compare; split?: (path: string) => void }) {
  const [point, popup] = useState<Point>();
  const [target, choose] = useState<Target>();
  const [action, edit] = useState<'create' | 'mkdir' | 'rename'>();
  const [name, setName] = useState('');
  const [clipboard, clip] = useState<Transfer>();
  const dragging = useRef<Target | undefined>(undefined);
  const [hover, highlight] = useState<string>();
  async function transfer(item: Transfer, directory: string) {
    const { path, copy } = item;
    const leaf = path.split('/').pop()!;
    const prefix = directory ? `${directory}/` : '';
    let destination = prefix + leaf;
    if (path === destination) {
      if (!copy) return store.toast('已在目标目录中');
      const dot = leaf.lastIndexOf('.');
      destination = prefix + (dot > 0 ? `${leaf.slice(0, dot)} 副本${leaf.slice(dot)}` : `${leaf} 副本`);
    }
    if (directory === path || directory.startsWith(`${path}/`)) return store.toast('不能移至自身或子目录');
    if (!copy && !await store.confirmDialog({ title: '移动项目文件？', body: `${path} → ${destination}`, confirmLabel: '移动', danger: false })) return;
    if (store.output.project !== project || project.busy || project.running) return;
    if (project.tabs.some(tab => tab.path === destination || (!copy && (tab.path === path || tab.path.startsWith(`${path}/`))))) return store.toast('请先关闭相关文件标签');
    project.busy = true; project.update();
    try {
      await project.call(copy ? 'copy' : 'move', path, { text: destination });
      if (!copy) project.relocate(path, destination);
      if (directory) project.expanded.add(directory);
      clip(undefined); choose(undefined); edit(undefined);
      store.toast(`已${copy ? '复制' : '移动'}到 ${destination}`);
    } catch (reason) { store.toast(String(reason)); }
    finally { project.busy = false; void project.synchronize(); }
  }
  function drag(item?: Target) {
    if (!project.info.trusted || project.info.pluginOnly || project.busy || project.running) return {};
    const directory = item?.path ?? '';
    return {
      draggable: !!item,
      onDragStart(event: DragEvent) {
        if (!item) return;
        dragging.current = item;
        event.dataTransfer.effectAllowed = item.folder ? 'move' : 'copyMove';
        event.dataTransfer.setData(dragType, item.path);
      },
      onDragEnd() { dragging.current = undefined; highlight(undefined); },
      onDragOver(event: DragEvent) {
        if (!dragging.current || (item && !item.folder) || !event.dataTransfer.types.includes(dragType)) return;
        event.preventDefault(); highlight(directory);
        event.dataTransfer.dropEffect = event.altKey && !dragging.current.folder ? 'copy' : 'move';
      },
      onDragLeave() { highlight(undefined); },
      onDrop(event: DragEvent) {
        const source = dragging.current;
        if (!source || (item && !item.folder) || event.dataTransfer.getData(dragType) !== source.path) return;
        event.preventDefault(); dragging.current = undefined; highlight(undefined);
        void transfer({ ...source, copy: event.altKey && !source.folder }, directory);
      },
      'data-drop': hover === directory,
    };
  }
  async function trash(item: Target) {
    const path = item.path;
    if (!await store.confirmDialog({ title: '移至系统废纸篓？', body: `${path}${item.folder ? ' 及其所有内容' : ''} 将从项目中移出。`, confirmLabel: '移至废纸篓', danger: true })) return;
    if (store.output.project !== project || project.busy || project.running) return;
    if (project.tabs.some(tab => tab.path === path || tab.path.startsWith(`${path}/`))) return store.toast('请先关闭相关文件标签');
    project.busy = true; project.update();
    try {
      await project.call('trash', path);
      project.relocate(path); choose(undefined); edit(undefined);
      store.toast('已移至系统废纸篓');
    } catch (reason) { store.toast(String(reason)); }
    finally { project.busy = false; void project.synchronize(); }
  }
  const folder = target?.folder ? target.path : target?.path.split('/').slice(0, -1).join('/') ?? '';
  function start(next: typeof action) {
    setName(next === 'rename' ? target!.path.split('/').pop()! : '');
    edit(next);
  }
  async function submit() {
    if (!action || project.busy || project.running || !name.trim()) return;
    if (/[/\\:]/.test(name) || ['.', '..', '.git'].includes(name.toLowerCase())) return store.toast('请输入单个有效名称');
    const path = action === 'rename' ? target!.path : folder ? `${folder}/${name}` : name;
    if (action === 'rename' && project.tabs.some(tab => tab.path === path || tab.path.startsWith(`${path}/`))) return store.toast('请先关闭相关文件标签再重命名');
    project.busy = true; project.update();
    try {
      await project.call(action, path, { text: name });
      if (action === 'rename') project.relocate(path, path.slice(0, path.lastIndexOf('/') + 1) + name);
      else if (folder) project.expanded.add(folder);
      edit(undefined); choose(undefined);
      if (action === 'create' && store.output.project === project) open(path);
    } catch (reason) { store.toast(String(reason)); }
    finally { project.busy = false; void project.synchronize(); }
  }
  const file = target && !target.folder ? target.path : '';
  const code = project.codes.get(file);
  const writable = project.info.trusted && !project.info.pluginOnly;
  const locked = project.busy || project.running;
  async function quote() {
    try {
      const draft = project.tabs.find(item => item.path === file);
      const text = draft?.text ?? await project.call<string>('read', file);
      if (store.output.project === project) project.quote(file, 1, text);
    } catch (reason) { store.toast(String(reason)); }
  }
  return <div className="project-file-area" onContextMenu={event => {
    if (event.defaultPrevented || event.currentTarget !== event.target) return;
    event.preventDefault();
    choose(undefined); edit(undefined);
    popup({x:event.clientX, y:event.clientY});
  }}>
    <div className="project-file-actions" {...drag()}>
      <b title={project.info.name}>{project.info.name}</b>
      {writable && <button title="新建文件" aria-label="新建文件" onClick={() => { choose(undefined); start('create'); }}><Icon name="i-plus" /></button>}
      <button title="刷新项目" aria-label="刷新项目" onClick={() => void project.synchronize()}><Icon name="i-refresh" /></button>
      <button title="文件树操作" aria-label="文件树操作" onClick={event => { choose(undefined); popup({x:event.clientX,y:event.clientY}); }}><Icon name="i-more" /></button>
      {clipboard && <button disabled={locked} onClick={() => transfer(clipboard,'')}>粘贴到根目录</button>}
      {point && <Popup point={point} close={() => popup(undefined)} items={[
        !!file && ['打开', () => open(file)],
        !!file && !!split && file !== project.active && ['在右侧打开', () => split!(file)],
        !!file && ['添加到对话', quote],
        !!file && [project.favorites.includes(file) ? '取消收藏' : '收藏文件', () => project.pin(file)],
        !!file && [project.contextFiles.includes(file) ? '移出上下文' : '加入上下文', () => { try { project.toggleContext(file); } catch (reason) { store.toast(String(reason)); } }],
        !!target && ['引用路径', () => project.insert?.(`项目路径 ${JSON.stringify(target.path)}`)],
        !project.info.pluginOnly && !!target?.folder && ['在此文件夹中搜索', () => {
          project.search.directory = folder;
          project.search.filtersOpen = true;
          project.command = 'content';
          project.update();
        }],
        !!target && ['复制相对路径', () => pathAction(project,target.path,'relative')],
        ['复制完整路径', () => pathAction(project,target?.path ?? '','absolute')],
        [project.info.pluginOnly ? '在资源管理器中显示' : '在 Finder 中显示', () => pathAction(project,target?.path ?? '','reveal')],
        writable && !file && ['新建文件', () => start('create'), locked],
        writable && !file && ['新建目录', () => start('mkdir'), locked],
        writable && !!target && ['重命名', () => start('rename'), locked],
        writable && !!file && ['复制文件', () => clip({path:file, folder:false, copy:true})],
        writable && !!file && ['创建副本', () => transfer({path:file,folder:false,copy:true},folder), locked],
        writable && !!target && ['剪切', () => clip({...target,copy:false})],
        !!clipboard && ['粘贴', () => transfer(clipboard,folder), locked],
        !!clipboard && ['取消粘贴', () => clip(undefined)],
        !target && ['折叠全部', () => { project.expanded.clear(); project.rememberLayout(); }],
        !target && ['刷新项目', () => void project.synchronize()],
        !!code && code !== '??' && !isConflict(code) && ['查看 Git 差异', () => compare(code[1] === ' ' ? 'staged' : 'working',file,`差异 · ${file}`)],
        !!file && !!project.status && ['文件历史', () => { project.historyPath = file; open(file); }],
        writable && !!target && ['移至废纸篓', () => trash(target), locked, true],
      ]} />}
      {action && <form onSubmit={event => { event.preventDefault(); void submit(); }}>
        <input autoFocus aria-label="名称" placeholder={action === 'rename' ? '新名称' : '名称'} value={name} onChange={event => setName(event.target.value)} onKeyDown={event => { if (event.key === 'Escape') edit(undefined); }} />
        <button disabled={project.busy || project.running || !name.trim()}>确定</button><button type="button" onClick={() => edit(undefined)}>取消</button>
      </form>}
    </div>
    <ReviewFiles project={project} />
    <Tree project={project} drag={drag} path="" open={open} version={project.treeVersion} menu={(item, point) => { choose(item); edit(undefined); popup(point); }} />
    <Shortcuts project={project} open={open} />
  </div>;
}

const changeLabels: Record<string, string> = {
  A: '已新增，尚未提交', U: '未跟踪', M: '已修改，尚未提交', R: '已重命名，尚未提交', '!': '存在合并冲突',
};

function Tree({ project, path, open, version, menu, drag }: Props & { path: string; version: number; menu: (target: Target, point: Point) => void; drag: (item: Target) => React.HTMLAttributes<HTMLDivElement> }) {
  const [entries, set] = useState<Entry[]>();
  const [error, fail] = useState('');
  useEffect(() => {
    let active = true;
    fail('');
    project.call<Entry[]>('list', path).then(items => {
      if (active) set(items.sort((left, right) => Number(right.folder) - Number(left.folder) || left.name.localeCompare(right.name)));
    }).catch(reason => { if (active) fail(String(reason)); });
    return () => { active = false; };
  }, [project, path, version]);
  if (error || !entries?.length) return <p>{error || (entries ? '空目录' : '读取中…')}</p>;
  return <><div className="project-tree">{entries.map(({ name, folder }) => {
    const file = path ? `${path}/${name}` : name;
    const expanded = project.expanded.has(file);
    const code = project.codes.get(file);
    const review = project.review.files.get(file);
    const pending = review || (folder && !expanded && [...project.review.files.keys()].some(path => path.startsWith(`${file}/`)));
    const badge = folder ? project.folderBadges.get(file) : code && gitBadge(code);
    const hint = !badge ? undefined : folder
      ? (badge === '!' ? '目录内存在合并冲突' : '目录内有未提交的变更')
      : changeLabels[badge] ?? '尚未提交';
    return <div key={file}>
      <div className="project-row" {...drag({ path: file, folder })} onContextMenu={event => { event.preventDefault(); menu({ path: file, folder }, {x:event.clientX,y:event.clientY}); }}>
      <button title={file} aria-expanded={folder ? expanded : undefined} aria-current={file === project.active} onClick={() => {
        if (!folder) return open(file);
        if (expanded) project.expanded.delete(file); else project.expanded.add(file);
        project.rememberLayout();
      }}>
        {folder ? <Icon name={expanded ? 'i-chev-d' : 'i-folder'} /> : <FileIcon path={name} />}
        <span data-status={folder ? undefined : badge} title={hint && `${file} · ${hint}`}>{name}</span>
        {pending && <i className="review-dot" title={review?.conflict || (review ? `AI 修改 ${review.blocks.length} 处 · ${stats([review])}` : '目录内有 AI 修改待审阅')} />}
        {badge && <em data-status={badge} title={hint} aria-label={hint}>{folder ? '●' : badge}</em>}
      </button>
      <button aria-label={`操作 ${file}`} onClick={event => { const rect = event.currentTarget.getBoundingClientRect(); menu({ path: file, folder }, {x:rect.left,y:rect.bottom}); }}>•••</button></div>
      {folder && expanded && <Tree project={project} drag={drag} path={file} open={open} version={version} menu={menu} />}
    </div>;
  })}</div>{!path && <Context project={project} entries={entries} />}</>;
}
