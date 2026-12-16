import { Dropdown } from '../components/Dropdown';
import { Markdown } from '../components/markdown';
import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import { useMenuFocus } from '../components/focus';
import { category, renderer } from '../features/preview/registry';
import { copyText } from '../lib/clipboard';
import { dirOf, formatBytes } from '../lib/format';
import { fileSource, useBlob, useResource } from '../features/preview/source';
import { folderLabel, workspaceFile } from '../lib/native-files';
import { useTabScroll } from '../components/use-tab-scroll';
import { Icon, type IconName } from '../components/icons';
import { Viewer } from '../features/preview/Viewer';
import type { Artifact } from '../lib/artifacts';
import { store } from '../lib/store';
import { pathAction } from '../features/project/Workbench';

function showFolder(agent: string, file: Artifact) {
  if (file.draft) return;
  if (!file.project) return workspaceFile(agent, dirOf(file.path), 'open_directory');
  const project = store.output.project;
  if (project) return pathAction(project, file.path, 'reveal');
}

type Props = { files: Artifact[]; agent: string; visible: boolean; toggleSize: () => void; revealChat: () => void };
type MenuTarget = { path: string; left: number; top: number };

function FileBadge({ agent, file, status, thumbnail = false }: { agent: string; file: Artifact; status: string; thumbnail?: boolean }) {
  const target = useRef<HTMLSpanElement>(null);
  const [visible, setVisible] = useState(false);
  useEffect(() => {
    const observer = new IntersectionObserver(([entry]) => setVisible(entry.isIntersecting));
    observer.observe(target.current!);
    return () => observer.disconnect();
  }, []);
  const { value } = useResource(async signal => {
    if (!visible) return;
    const source = fileSource({ agent, path: file.path }, signal);
    return thumbnail ? source.thumbnail() : source.size();
  }, [visible, agent, file.path, file.revision, thumbnail]);
  const url = useBlob(value instanceof Uint8Array ? value : undefined);
  return <span ref={target}>{thumbnail ? url ? <img alt="" src={url} /> : <Icon name="i-img" /> :
    <>{status} · {typeof value === 'number' ? formatBytes(value) : '—'}</>}</span>;
}

function fileIcon(path: string): IconName {
  if (renderer(path) === 'html') return 'i-globe';
  return ({ archive: 'i-folder', sheet: 'i-sheet', image: 'i-img', media: 'i-play', code: 'i-code', doc: 'i-doc', other: 'i-file' } as const)[category(path)];
}

function TabMenu({ target, agent, file, dismiss }: { target: MenuTarget; agent: string; file: Artifact; dismiss: () => void }) {
  const menu = useMenuFocus(true, dismiss);
  const { path, left, top } = target;
  const { tabs } = store.output;
  useLayoutEffect(() => {
    const node = menu.current!;
    node.style.left = `${Math.max(6, Math.min(left, innerWidth - node.offsetWidth - 6))}px`;
    node.style.top = `${Math.max(6, Math.min(top, innerHeight - node.offsetHeight - 6))}px`;
    window.addEventListener('resize', dismiss);
    return () => window.removeEventListener('resize', dismiss);
  }, [menu, left, top, dismiss]);
  return createPortal(<div role="menu" aria-label="产出标签操作" className="ctx-menu" ref={menu} onClick={dismiss}>
    <button role="menuitem" onClick={() => store.closeArtifact(path)}>关闭</button>
    <button role="menuitem" disabled={tabs.length < 2} onClick={() => store.closeArtifact(path, 'others')}>关闭其他</button>
    <button role="menuitem" disabled={tabs.at(-1) === path} onClick={() => store.closeArtifact(path, 'right')}>关闭右侧</button>
    <button role="menuitem" onClick={() => store.closeArtifact(path, 'all')}>关闭全部</button>
    <hr />
    <button role="menuitem" onClick={() => void copyText(path.split('/').pop()!, '文件名')}>复制文件名</button>
    <button role="menuitem" onClick={() => void copyText(path, '相对路径')}>复制相对路径</button>
    {!file.draft && <button role="menuitem" onClick={() => void showFolder(agent, file)}>{folderLabel}</button>}
  </div>, document.body);
}

function DraftPreview({ file, visible }: { file: Artifact; visible: boolean }) {
  const draft = file.draft!;
  const pane = useRef<HTMLDivElement>(null);
  const pinned = store.output.pinnedSelection;
  const remember = () => {
    if (store.output.pinnedSelection && pane.current) store.output.reading = { path: file.path, turn: file.turn, top: pane.current.scrollTop };
  };
  const pause = () => {
    if (!store.output.pinnedSelection) store.openArtifact(file.path);
    remember();
  };
  useLayoutEffect(() => {
    const node = pane.current;
    if (node && visible && !pinned) node.scrollTop = node.scrollHeight;
  }, [draft.text, visible, pinned]);
  return <div ref={pane} className="draft-preview" tabIndex={0} aria-label="未保存的草稿"
    onPointerDown={pause} onScroll={remember} onWheel={event => { if (event.deltaY < 0) pause(); }}
    onKeyDown={event => { if (['ArrowUp', 'Home', 'PageUp'].includes(event.key)) pause(); }}>
    {!draft.text ? <span>{draft.truncated ? '内容过长，保存后可查看全文' : '等待正文…'}</span>
      : /\.(md|markdown|mdx)$/i.test(file.path) ? <Markdown text={draft.text} passive /> : <pre>{draft.text}</pre>}
  </div>;
}

export default function OutputWorkspace({ files, agent, visible, toggleSize, revealChat }: Props) {
  const { active, tabs, updated, project } = store.output;
  const [menu, showMenu] = useState<MenuTarget>();
  const recent = [...files].reverse().sort((first, second) => second.order - first.order);
  const latest = recent[0]?.turn;
  const current = files.find(item => item.path === active);
  const reading = store.output.reading;
  const menuFile = menu && files.find(item => item.path === menu.path);
  const saved = recent.filter(item => !item.draft);
  const following = recent.find(item => item.draft && item.draft.status !== 'failed');
  const images = current && !current.draft && !current.project && renderer(current.path) === 'image' ? saved.filter(item => !item.project && renderer(item.path) === 'image') : [];
  const tabStrip = useTabScroll(active, visible ? tabs.length : 0);
  const [visited, setVisited] = useState(visible);
  useEffect(() => {
    if (visible) setVisited(true);
    else showMenu(undefined);
  }, [visible]);
  if (!visited && !visible) return null;
  return <section className="outputs" hidden={!visible} aria-label="会话产出">
    <div className="output-bar">
      <div className="output-tabs" ref={tabStrip} role="tablist" aria-label="打开的文件">
        {tabs.map(path => {
          const name = path.split('/').pop();
          const label = files.filter(item => item.name === name).length > 1 ? path : name;
          return <div key={path} className={active === path ? 'selected' : ''}
            onMouseDown={event => { if (event.button === 1) event.preventDefault(); }}
            onAuxClick={event => { if (event.button === 1) store.closeArtifact(path); }}
            onContextMenu={event => {
              event.preventDefault();
              const rect = event.currentTarget.getBoundingClientRect();
              showMenu({ path, left: event.clientX || rect.left, top: event.clientY || rect.bottom });
            }}>
            <button role="tab" aria-selected={active === path} data-tip={path} onDoubleClick={toggleSize}
              onClick={() => store.openArtifact(path)}><Icon name={fileIcon(path)} /><span>{label}</span>{updated?.has(path) && <i aria-label="已更新" />}</button>
            <button className="icon-btn" data-tip="关闭标签" aria-label={`关闭 ${label}`} onClick={() => store.closeArtifact(path)}><Icon name="i-x" /></button>
          </div>;
        })}
      </div>
      <Dropdown label="全部产出文件" title="全部产出文件" variant="ghost" className="output-list" icon="i-files" caption={`${files.length}`} value={active} searchable={files.length > 6}
        choose={path => path === ':folder' ? void showFolder(agent, current ?? saved[0]) : store.openArtifact(path)} items={[
          ...recent.map(item => ({ value: item.path, label: item.name, searchText: item.path, detail: item.path.includes('/') ? dirOf(item.path) : undefined, icon: fileIcon(item.path),
            badge: item.draft ? item.action : item.project ? (updated?.has(item.path) ? '已更新' : item.action) : <FileBadge agent={agent} file={item} status={updated?.has(item.path) ? '已更新' : item.action} />, group: item.turn === latest ? '最近一轮产出' : '之前生成' })),
          ...(!current?.draft && saved.length ? [{ value: ':folder', label: folderLabel, icon: 'i-folder' as const }] : [])] } />
    </div>
    {menu && menuFile && visible && tabs.includes(menu.path) && <TabMenu target={menu} file={menuFile} agent={agent} dismiss={() => showMenu(undefined)} />}
    {(current?.draft || (following && store.output.pinnedSelection)) && <div className="draft-status">
      <span>{current?.draft ? `草稿 · ${current.action}${current.draft.truncated ? ' · 仅预览部分内容' : ''}` : '有新草稿'}</span>
      {following && store.output.pinnedSelection && <button onClick={() => store.openArtifact(following.path, true)}>跟随生成</button>}
    </div>}
    {current?.draft ? <DraftPreview key={current.draft.id} file={current} visible={visible} /> : current ? <Viewer output key={JSON.stringify([agent, current.project && project?.info.id, current.path])} file={current}
      initialScroll={reading && reading.path === current.path && reading.turn === current.turn ? reading.top : undefined}
      files={files.filter(file => !file.draft && file.project === current.project)} agent={agent} revealChat={revealChat} project={current.project ? project : undefined} /> :
      <div className="recent-outputs"><b>最近产出</b>{recent.slice(0, 8).map(file =>
        <button key={file.path} aria-label={file.path} data-tip={file.path} onClick={() => store.openArtifact(file.path)}>
          <Icon name={fileIcon(file.path)} /><span>{file.path}</span><small>{file.action}</small>
        </button>)}{recent.length > 8 && <small>从右上角文件列表查看全部 {recent.length} 个文件</small>}</div>}
    {visible && images.length > 1 && <div className="output-gallery" aria-label="图片缩略图">{images.map(file =>
      <button key={file.path} data-tip={file.path} aria-label={file.path} aria-pressed={file.path === active} onClick={() => store.openArtifact(file.path)}>
        <FileBadge agent={agent} file={file} thumbnail status="" />
      </button>)}</div>}
  </section>;
}
