import { Fragment, lazy, Suspense, useEffect, useLayoutEffect, useRef, useState, useSyncExternalStore } from 'react';
import { Icon } from '../../components/icons';
import { useTabScroll } from '../../components/use-tab-scroll';
import { store } from '../../lib/store';
import { branchLabel, tabLabel, type Project, type ProjectJump, type Tab } from './model';
import { FileIcon, Popup, pathAction, type Point } from './Workbench';
import { Files } from './Navigation';
import { Search } from './SearchPanel';
import { GitPanel } from './git/GitPanel';
import Console from './Console';
import { Dropdown } from '../../components/Dropdown';
import { Patch } from './Patch';
const Preview = lazy(() => import('./Preview'));

const Editor = lazy(() => import('./Editor'));

function Divider({ vertical = false, split = false }: { vertical?: boolean; split?: boolean }) {
  const nav = vertical && !split;
  const key = split ? '--project-split' : nav ? '--project-nav-pixels' : '--project-console-height';
  const initial = split ? 50 : nav ? 208 : 30;
  const min = nav ? 180 : 20;
  const max = split ? 80 : nav ? 440 : 75;
  const clamp = (value: number) => Math.min(max, Math.max(min, Math.round(value)));
  const [size, set] = useState(() => {
    try { return clamp(Number(localStorage.getItem(key)) || initial); } catch { return initial; }
  });
  const handle = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    handle.current?.parentElement?.style.setProperty(key, `${size}${nav ? 'px' : '%'}`);
    try { localStorage.setItem(key, String(size)); } catch { return; }
  }, [key, size, nav]);
  return <div ref={handle} className="project-divider" role="separator" tabIndex={0} aria-label={split ? '分屏比例' : vertical ? '导航宽度' : '终端高度'}
    aria-orientation={vertical ? 'vertical' : 'horizontal'} aria-valuemin={min} aria-valuemax={max} aria-valuenow={size}
    title="拖动调整，双击重置" onDoubleClick={() => set(initial)} onKeyDown={event => {
      const step = split ? ['ArrowLeft','ArrowRight','ArrowUp','ArrowDown'] : vertical ? ['ArrowRight', 'ArrowLeft'] : ['ArrowDown', 'ArrowUp'];
      if (!step.includes(event.key)) return;
      event.preventDefault(); set(clamp(size + (step.indexOf(event.key) % 2 ? 1 : -1) * (nav ? 10 : 2)));
    }} onPointerDown={event => event.currentTarget.setPointerCapture(event.pointerId)} onPointerMove={event => {
      if (!event.currentTarget.hasPointerCapture(event.pointerId)) return;
      const rect = event.currentTarget.parentElement!.getBoundingClientRect();
      set(clamp(nav ? rect.right - event.clientX : 100 * (vertical ? (event.clientX - rect.left) / rect.width : (rect.bottom - event.clientY) / rect.height)));
    }} />;
}

export default function ProjectPanel({ project, active }: { project: Project; active: boolean }) {
  useSyncExternalStore(project.subscribe, project.snapshot);
  const panel = useRef<HTMLDivElement>(null);
  const [width, resize] = useState(0);
  const [footer, attach] = useState<HTMLDivElement | null>(null);
  const [drawer, reveal] = useState(false);
  const [maxDock, maximize] = useState(false);
  const shellNotice = useRef(false);
  const [context, menu] = useState<{item: Tab; point: Point}>();
  const [sidePreview, renderSide] = useState('');
  const compact = width < 640;
  const wide = width > 1000;
  const section = project.navigation;
  const preview = project.diffs.find(item => item.title === project.activeDiff);
  const empty = !project.active && !preview;
  const visible = compact ? drawer || empty : !project.navHidden || empty;
  useLayoutEffect(() => {
    if (!active) return;
    const element = panel.current!;
    resize(element.clientWidth);
    const observer = new ResizeObserver(entries => resize(entries[0].contentRect.width));
    observer.observe(element);
    return () => observer.disconnect();
  }, [active]);
  const tabStrip = useTabScroll(preview?.title ?? project.active, project.tabs.length + project.diffs.length);
  function select(next: Project['navigation'], toggle = false) {
    const hide = toggle && section === next && visible && !empty;
    if (next === 'git' && section !== next) project.gitView = 'changes';
    project.navigation = next;
    if (!compact) project.navHidden = hide;
    reveal(compact && !hide); concentrate(false); maximize(false); project.update();
  }
  const [jump, locate] = useState<ProjectJump>();
  const [searchKey, resetSearch] = useState(0);
  const [zen, concentrate] = useState(false);
  const history = useRef({ paths: project.active ? [project.active] : [] as string[], at: project.active ? 0 : -1, closed: [] as string[] }).current;
  const request = useRef(0);
  const tab = project.tabs.find(item => item.path === project.active);
  const side = wide && tab && sidePreview === tab.path;
  const second = wide && !side ? project.tabs.find(item => item.path === project.split && item !== tab) : undefined;
  function split(path: string) {
    if (!wide || !tab) return;
    renderSide(''); project.split = path === tab.path ? '' : path;
    project.activeDiff = ''; reveal(false); project.rememberLayout();
  }
  const dragging = useRef('');
  const { status, info } = project;
  function command(action: NonNullable<Project['command']>) {
    if (info.pluginOnly) return select('files');
    if (action === 'terminal') {
      maximize(false); concentrate(false); reveal(false);
      if (project.consoleOpen) { project.consoleOpen = false; project.update(); }
      else void project.openShell().then(() => {
        if (!project.info.trusted && !shellNotice.current) {
          shellNotice.current = true;
          store.toast('编辑器仍为只读，终端命令可使用你的系统权限修改文件');
        }
      }).catch(reason => store.toast(String(reason)));
      return;
    }
    if (action === 'git') return select(action);
    project.search.kind = action === 'search' ? 'names' : action;
    resetSearch(value => value + 1);
    select('search');
  }
  useEffect(() => {
    if (active && project.command) { command(project.command); project.command = undefined; }
  }, [active, project, project.command]);
  useEffect(() => {
    const target = project.locationRequest;
    if (!active || !target) return;
    project.locationRequest = undefined;
    if (target.diff) { void compare(target.diff, target.path, `差异 · ${target.path}`); return; }
    if (!target.reference) { void open(target.path, false, target); return; }
    const token = ++request.current;
    void project.resolveReference(target.path, target.reference).then(result => {
      if (token !== request.current) return;
      if (result.path !== undefined) return open(result.path, false, target);
      if (result.search) {
        project.search.terms.names = target.path;
        project.search.directory = project.search.include = project.search.exclude = '';
        command('search');
      }
      store.toast(result.message);
    }).catch(reason => { if (token === request.current) store.toast(String(reason)); });
  }, [active, project, project.locationRequest]);
  useEffect(() => {
    if (!active) return;
    function shortcut(event: KeyboardEvent) {
      if (event.key === 'Escape' && !event.defaultPrevented && !document.querySelector('[role=menu]')) { reveal(false); maximize(false); concentrate(false); }
      if (event.defaultPrevented || event.isComposing || event.altKey || !(event.metaKey || event.ctrlKey) || document.querySelector('[aria-modal="true"]')) return;
      const key = event.key.toLowerCase();
      if (key === 'p' && !event.shiftKey) {
        event.preventDefault(); command('search');
      } else if (key === 'f' && event.shiftKey) {
        event.preventDefault(); command('content');
      } else if (key === 't' && !event.shiftKey) {
        event.preventDefault(); command('symbols');
      } else if (key === '`') {
        event.preventDefault(); command('terminal');
      }
    }
    window.addEventListener('keydown', shortcut);
    return () => window.removeEventListener('keydown', shortcut);
  }, [active, project, section, visible, empty, compact]);
  useEffect(() => {
    const refresh = () => { if (!project.running && !project.busy) void project.synchronize(); };
    window.addEventListener('focus', refresh);
    return () => { window.removeEventListener('focus', refresh); request.current++; };
  }, [project]);
  function back() { request.current++; project.activeDiff = ''; project.update(); }
  function activate(path: string, target?: ProjectJump, position?: number) {
    if (!path) concentrate(false);
    if (position !== undefined) history.at = position;
    else if (path && history.paths[history.at] !== path) {
      history.paths = [...history.paths.slice(0, history.at + 1), path].slice(-60);
      history.at = history.paths.length - 1;
    }
    history.closed = history.closed.filter(item => item !== path);
    locate(target);
    request.current++;
    if (project.split === path) project.split = project.tabs.some(item => item.path === project.active) ? project.active : '';
    project.activeDiff = '';
    reveal(false); maximize(false); renderSide('');
    project.active = path;
    project.track(path);
    project.rememberLayout();
  }
  async function open(path: string, reload = false, target?: ProjectJump, position?: number) {
    const review = project.review.files.get(path);
    if (review?.blocks[0] && !target && position === undefined) target = { line: review.blocks[0].line };
    const existing = project.tabs.find(item => item.path === path);
    if (existing && !reload) return activate(path, target, position);
    if (!existing && project.tabs.length >= 12) return store.toast('最多打开 12 个文件，请先关闭部分标签');
    const token = ++request.current;
    const before = existing?.text;
    if (existing && existing.base !== before && !await store.confirmDialog({ title: '重新载入文件？', body: '将放弃未保存的编辑内容。', confirmLabel: '重新载入', danger: true })) return;
    try {
      const media = /\.(png|jpe?g|gif|webp|avif|bmp|ico|pdf)$/i.test(path);
      const text = media ? '' : await project.call<string>('read', path);
      if (token !== request.current || existing?.text !== before || existing?.saving || (existing && !project.tabs.includes(existing))) return;
      const next = { path, base: text, text, media };
      if (existing) project.tabs.splice(project.tabs.indexOf(existing), 1, next);
      else project.tabs.push(next);
      activate(path, target, position);
    } catch (error) { if (token === request.current) store.toast(String(error)); }
  }
  async function close(item: Tab) {
    if (item.saving || project.busy) return;
    if (item.text !== item.base && !await store.confirmDialog({ title: '放弃未保存的修改？', body: item.path, confirmLabel: '放弃修改', danger: true })) return;
    request.current++;
    history.closed = [...history.closed, item.path].slice(-12);
    project.tabs = project.tabs.filter(entry => entry !== item);
    project.pinned.delete(item.path);
    if (project.split === item.path) project.split = '';
    if (project.active === item.path) activate(project.tabs.at(-1)?.path ?? '');
    else project.rememberLayout();
  }
  function closeGroup(others: boolean, anchor = tab, right = false) {
    if (project.busy) return;
    const closed = project.tabs.filter((item,index) => (!others || item !== anchor) && (!right || index > project.tabs.indexOf(anchor!)) && !item.saving && item.text === item.base && !project.pinned.has(item.path));
    if (!closed.length) return store.toast('没有可关闭的标签，已保留固定标签和未保存草稿');
    request.current++;
    history.closed = [...history.closed, ...closed.map(item => item.path)].slice(-12);
    project.tabs = project.tabs.filter(item => !closed.includes(item));
    if (closed.some(item => item.path === project.split)) project.split = '';
    if (tab && closed.includes(tab)) activate(project.tabs.at(-1)?.path ?? '');
    else project.rememberLayout();
  }
  async function saveAll() {
    const items = project.tabs.filter(item => item.text !== item.base).map(tab => ({ tab, text: tab.text, base: tab.base }));
    if (!items.length || project.busy || project.running || project.tabs.some(item => item.saving)) return;
    if (!await store.confirmDialog({ title: `保存 ${items.length} 个草稿？`, body: items.map(item => item.tab.path).join('\n'), confirmLabel: '全部保存', danger: false })) return;
    if (project.busy || project.running || store.output.project !== project) return;
    project.busy = true; project.update();
    let completed = 0;
    try {
      const disk = await Promise.all(items.map(item => project.call<string>('read', item.tab.path)));
      const changed = ({ tab, text, base }: typeof items[number]) => !project.tabs.includes(tab) || tab.conflict || tab.saving || tab.text !== text || tab.base !== base;
      if (items.some((item,index) => changed(item) || disk[index] !== item.base)) throw Error('文件或草稿已变化，请检查后重试');
      for (const item of items) {
        if (changed(item) || store.output.project !== project) throw Error('项目或草稿已变化');
        await project.call('save', item.tab.path, { base: item.base, text: item.text });
        item.tab.base = item.text; completed++;
      }
      store.toast(`已保存 ${completed} 个文件`);
    } catch (reason) { store.toast(`已保存 ${completed}/${items.length}：${reason}`); }
    finally { project.busy = false; void project.synchronize(); }
  }
  async function save(tab: Tab) {
    if (!tab || tab.saving || tab.text === tab.base || project.busy || project.running) return;
    const { text, base, path } = tab;
    tab.saving = true;
    project.update();
    try {
      await project.call('save', path, { text, base });
      tab.base = text;
      tab.conflict = false;
      void project.refresh();
      void project.review.load();
    } catch (error) { store.toast(String(error)); }
    finally { tab.saving = false; project.update(); }
  }
  async function compare(action: string, path: string, title: string, base?: string) {
    const token = ++request.current;
    try {
      const text = action === 'draft' ? (await project.call<{ patch: string }>('draft', path, { text: project.tabs.find(item => item.path === path)?.text })).patch
        : await project.call<string>(action, path, { base });
      if (token !== request.current) return;
      project.diffs = [...project.diffs.filter(item => item.title !== title), { title, text, action, path, base }].slice(-8);
      project.activeDiff = title; reveal(false); maximize(false); project.update();
    } catch (error) { store.toast(String(error)); }
  }
  function locateFile(path: string) {
    const parts = path.split('/');
    parts.forEach((_, index) => { if (index) project.expanded.add(parts.slice(0, index).join('/')); });
    select('files');
    requestAnimationFrame(() => panel.current?.querySelector(`.project-tree button[title="${CSS.escape(path)}"]`)?.scrollIntoView({block:'nearest'}));
  }
  function splitFile(path: string) {
    const original = project.active;
    if (project.tabs.some(item => item.path === path)) return split(path);
    void open(path).then(() => { if (project.active === path && original) { activate(original); split(path); } });
  }
  const selected = context?.item;
  const dirty = project.dirty;
  return <div ref={panel} hidden={!active} data-size={compact ? 'compact' : wide ? 'wide' : 'standard'} className={`project-panel${zen ? ' project-zen' : ''}${maxDock && project.consoleOpen ? ' dock-max' : ''}`}>
    <div className="workbench-main">
      <div className={`project-layout${visible ? '' : ' collapsed'}`} data-empty={empty}>
        {compact && visible && !empty && <button className="drawer-shade" aria-label="收起导航" onClick={() => reveal(false)} />}
        <div className="project-content">
          {(project.tabs.length > 0 || project.diffs.length > 0) && <div className="project-tab-bar">
          <div className="project-tabs" ref={tabStrip}>
          {project.tabs.map(item => <div key={item.path} aria-current={item === tab && !preview} draggable
            onContextMenu={event => { event.preventDefault(); menu({item, point:{x:event.clientX,y:event.clientY}}); }}
            onDragStart={event => { dragging.current = item.path; event.dataTransfer.setData('application/x-blockcell-tab', item.path); }}
            onDragEnd={() => { dragging.current = ''; }} onDragOver={event => { if (dragging.current) event.preventDefault(); }}
            onDrop={event => { event.preventDefault(); project.moveTab(dragging.current, item.path); dragging.current = ''; }}>
            <button title={item.path} onDoubleClick={() => concentrate(!zen)} onClick={() => activate(item.path)}>
              {project.pinned.has(item.path) ? <Icon name="i-pin" /> : <FileIcon path={item.path} />}<span>{tabLabel(project.tabs,item)}</span>{item.base !== item.text && '●'}
              {project.review.files.has(item.path) && <i className="review-dot" title="AI 修改待审阅" />}
            </button>
            <button aria-label={`关闭 ${item.path}`} disabled={item.saving} onClick={() => close(item)}><Icon name="i-x" /></button>
          </div>)}
          {project.diffs.map(diff => <div key={diff.title} aria-current={preview === diff}>
            <button title={diff.title} onClick={() => compare(diff.action, diff.path, diff.title, diff.base)}><Icon name="i-branch" /><span>{diff.title}</span></button>
            <button aria-label={`关闭 ${diff.title}`} onClick={() => { project.diffs = project.diffs.filter(item => item !== diff); if (preview === diff) back(); else project.update(); }}><Icon name="i-x" /></button>
          </div>)}
          </div>
          <Dropdown label="标签操作" placeholder="•••" items={[
            { value:'prev', label:'上一个文件', disabled: history.at < 1 }, { value:'next', label:'下一个文件', disabled: !history.paths[history.at+1] },
            { value: 'save', label: '全部保存 ⌘⇧S', disabled: !dirty },
            { value: 'reopen', label: '恢复关闭的文件', disabled: !history.closed.length },
            { value: 'others', label: '关闭其他已保存标签', disabled: !tab },
            { value: 'clean', label: '关闭已保存标签', disabled: !tab },
            { value: 'zen', label: zen ? '退出专注' : '专注编辑', disabled: !tab },
          ]} choose={action => {
            if (action === 'prev' || action === 'next') { const next = history.at + (action === 'prev' ? -1 : 1); void open(history.paths[next],false,undefined,next); }
            if (action === 'save') void saveAll();
            if (action === 'reopen') void open(history.closed.at(-1)!);
            if (action === 'others' || action === 'clean') closeGroup(action === 'others');
            if (action === 'zen') concentrate(!zen);
          }} />
          </div>}
          {selected && context && <Popup point={context.point} close={() => menu(undefined)} items={[
            ['关闭', () => close(selected)], ['关闭其他已保存标签', () => closeGroup(true,selected)], ['关闭右侧已保存标签', () => closeGroup(true,selected,true)],
            [project.pinned.has(selected.path) ? '取消固定' : '固定标签', () => project.pinTab(selected.path)],
            wide && selected !== tab && ['在右侧分屏', () => split(selected.path)],
            ['在文件树中定位', () => locateFile(selected.path)], ['复制相对路径', () => pathAction(project,selected.path,'relative')],
            ['复制完整路径', () => pathAction(project,selected.path,'absolute')], [info.pluginOnly ? '在资源管理器中显示' : '在 Finder 中显示', () => pathAction(project,selected.path,'reveal')],
          ]} />}
          {preview ? <Patch key={preview.title} wide={wide} preview={preview} back={back} /> : tab ?
            <Suspense fallback={<p>加载编辑器…</p>}><div className="project-panes">{[tab,second].map(item => item && <Fragment key={item.path}>{item === second && <Divider vertical split />}<div className="project-pane">
              {item === second && <button className="close-split" aria-label="关闭分屏" title="关闭分屏" onClick={() => split('')}><Icon name="i-x" /></button>}
              <Editor jump={item === tab ? jump : undefined} project={project} tab={item} saveAll={saveAll} save={() => save(item)} reload={() => open(item.path, true)} compare={() => compare('draft', item.path, `磁盘 → 草稿 · ${item.path}`)}
                footer={item === tab ? footer : null} secondary={item === second} split={wide ? () => { if (second || side) split(''); else if (project.tabs.length > 1) split(project.tabs.find(other => other !== tab)!.path); else store.toast('请再打开一个文件以分屏编辑'); } : undefined}
                previewSide={wide && item === tab ? () => renderSide(side ? '' : item.path) : undefined} />
            </div></Fragment>)}{side && <><Divider vertical split /><div className="project-pane"><div className="project-tools"><span>静态预览</span><button onClick={() => renderSide('')}>关闭预览</button></div><Preview project={project} tab={tab} /></div></>}</div></Suspense>
            : <div className="workbench-empty"><Icon name="i-code" /><b>{info.name}</b>{info.pluginOnly ? <button onClick={() => select('files')}>查看插件源码</button> : <button onClick={() => command('search')}>打开文件　⌘P</button>}</div>}
        </div>
        <Divider vertical />
        <div className="project-nav" data-section={section} hidden={!visible}>
          {section === 'files' && <Files project={project} open={open} compare={compare} split={wide && tab ? splitFile : undefined} />}
          {section === 'search' && visible && <Search key={searchKey} project={project} open={hit => hit.folder ? locateFile(hit.path) : void open(hit.path, false, hit.line ? { line: hit.line, column: hit.column, length: hit.length } : undefined)} />}
          {section === 'git' && <GitPanel key={project.info.id} active={active && visible && !zen} project={project} open={open} compare={compare} />}
        </div>
      </div>
      <nav className="activity-rail" aria-label="项目工具">
        <button aria-label="文件" data-tip="文件" aria-pressed={section === 'files' && visible} onClick={() => select('files', true)}><Icon name="i-files" /></button>
        {!info.pluginOnly && <><button aria-label="项目搜索" data-tip="项目搜索 ⌘P" aria-pressed={section === 'search' && visible} onClick={() => select('search', true)}><Icon name="i-search" /></button>
        {info.trusted && <button aria-label="Git" data-tip="源代码管理" aria-pressed={section === 'git' && visible} onClick={() => select('git', true)}><Icon name="i-branch" />{!!status?.files.length && <small>{status.files.length}</small>}</button>}
        <button aria-label="项目终端" data-tip="终端 ⌘`" data-running={project.consoleRunning} aria-pressed={project.consoleOpen} onClick={() => command('terminal')}><Icon name="i-term" /></button></>}
      </nav>
    </div>
    {project.consoleOpen && <><Divider /><Console project={project} max={maxDock} maximize={() => maximize(!maxDock)} /></>}
    <footer title={info.trusted ? '文件与命令使用此目录，仍遵循会话审批' : '编辑器只读，AI 使用默认工作区，手动终端仍可写入'}>
      {status && <button title={status.branch} onClick={() => { project.gitView = 'changes'; select('git'); }}><Icon name="i-branch" />{branchLabel(status.branch)}</button>}
      {info.pluginOnly ? '插件源码 · 只读预览' : <>{!info.trusted && '只读'}{info.watching === false && '监听受限'}</>}<div ref={attach} />
    </footer>
  </div>;
}
