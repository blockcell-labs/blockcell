import { Dropdown } from '../components/Dropdown';
import { lazy, Suspense, useEffect, useMemo, useRef, useState } from 'react';
import { ActionMenu, PageActions, RefreshAction } from '../components/page-actions';
import { ContextTarget } from '../components/context-menu';
import { finder, folderLabel, workspaceFile } from '../lib/native-files';
import { isTauri } from '../lib/tauri';
import { Icon, type IconName } from '../components/icons';
import { Busy, Empty, LoadError, SkeletonRows } from '../components/ui';
import { store, useApp } from '../lib/store';
import { Viewer } from '../features/preview/Viewer';
import { fileSource, useBlob, useResource } from '../features/preview/source';
import { formatBytes } from '../lib/format';
import type { FileRow } from '../lib/fixtures';

const MarkdownEditor = lazy(() => import('../features/preview/MarkdownEditor'));

function editable(path: string) {
  return /\.md$/i.test(path) && !path.split('/').some(part => part.startsWith('.')) &&
    (!/^memory\//i.test(path) || path === 'memory/MEMORY.md');
}

const TYPE_ICON: Record<string, IconName> = {
  doc: 'i-doc',
  sheet: 'i-sheet',
  code: 'i-code',
  dir: 'i-folder',
  other: 'i-file',
};
const TYPE_LABEL: Record<string, string> = {
  doc: '文档',
  sheet: '表格',
  code: '代码', image: '图片', archive: '压缩包', media: '影音',
  dir: '目录',
  other: '其它',
};

const FILTERS = [
  { id: 'all', label: '全部' },
  { id: 'dir', label: '目录' },
  { id: 'doc', label: '文档' },
  { id: 'sheet', label: '表格' },
  { id: 'code', label: '代码' },
  { id: 'image', label: '图片' },
  { id: 'archive', label: '压缩包' },
  { id: 'media', label: '影音' },
] as const;

function Thumbnail({ file, agent }: { file: FileRow; agent: string }) {
  const target = useRef<HTMLSpanElement>(null);
  const [visible, setVisible] = useState(false);
  useEffect(() => {
    const observer = new IntersectionObserver(([entry]) => setVisible(entry.isIntersecting));
    observer.observe(target.current!);
    return () => observer.disconnect();
  }, []);
  const { value } = useResource(async signal => {
    if (visible && file.path && file.type === 'image') return fileSource({ agent, path: file.path }, signal).thumbnail();
  }, [visible, agent, file.path, file.time]);
  const url = useBlob(value);
  return <span className="file-thumb" ref={target}>{url && value ? <img alt="" src={url} /> : <Icon name={TYPE_ICON[file.type] ?? 'i-file'} />}</span>;
}

export default function FilesView() {
  const [grid, setGrid] = useState(false);
  const [expanded, expand] = useState(false);
  const [width, resize] = useState(() => Number(localStorage.getItem('files.preview.width')) || 52);
  const split = useRef<HTMLDivElement>(null);
  const app = useApp();
  const filter = app.filters.files ?? 'all';
  const setFilter = (value: string) => store.setFilter('files', value);
  // 默认不显示点文件：工作区里常年躺着 .DS_Store 和 .system_events.json.tmp.*，
  // 一屏全是这些会盖住真正要找的产出。要看得见就显式打开。
  const [showHidden, setShowHidden] = useState(false);
  const [order, setOrder] = useState('default');
  const inputRef = useRef<HTMLInputElement>(null);

  const load = app.loads.files;
  const firstLoad = app.live && load.loading && app.files.length === 0;
  const uploading = Boolean(app.pending['file:upload']);

  const visible = useMemo(
    () => app.files.filter((f) => showHidden || !f.name.startsWith('.')),
    [app.files, showHidden],
  );
  const hiddenCount = app.files.length - visible.length;

  const counts = useMemo(() => {
    const base: Record<string, number> = { all: visible.length };
    for (const file of visible) base[file.type] = (base[file.type] ?? 0) + 1;
    return base;
  }, [visible]);

  const list = visible.filter(file => (filter === 'all' || file.type === filter) &&
    store.matchesPageQuery(file.name, file.source));
  if (order !== 'default') list.sort((left, right) =>
    Number(Boolean(right.isDir)) - Number(Boolean(left.isDir)) ||
    (order === 'size' && !left.isDir ? sizeOf(right) - sizeOf(left) : 0) ||
    left.name.localeCompare(right.name, 'zh-CN', { numeric: true }));
  const crumbs = crumbsOf(app.filePath);
  const preview = app.filePreview;
  const current = preview && list.find(item => item.path === preview.path);
  const editing = app.fileEdit;
  useEffect(() => {
    if (editing) return;
    if (!current) { expand(false); return; }
    function onKey(event: KeyboardEvent) {
      if (event.defaultPrevented || event.isComposing || event.ctrlKey || event.metaKey || event.altKey || document.querySelector('[aria-modal=true],.tray,[role=menu]') ||
          (event.target as HTMLElement)?.closest('input,textarea,select,video,audio,[contenteditable=true]')) return;
      if (event.key === 'Escape') {
        if (expanded) expand(false); else store.closePreview();
      } else if (event.code === 'Space' && (!(event.target as HTMLElement)?.closest('button') || (event.target as HTMLElement)?.closest('.fname'))) {
        expand(!expanded);
      } else if (event.key === 'ArrowUp' || event.key === 'ArrowDown') {
        const eligible = list.filter(item => item.path && !item.isDir);
        const next = eligible[eligible.findIndex(item => item.path === preview?.path) + (event.key === 'ArrowDown' ? 1 : -1)];
        if (next?.path) store.openFile(next.path);
      } else return;
      event.preventDefault();
    }
    document.addEventListener('keydown', onKey);
    return () => document.removeEventListener('keydown', onKey);
  }, [current, list, expanded, preview, editing]);
  const totalSize = list.reduce((total, file) => total + (file.bytes ?? sizeOf(file)), 0);
  const directory = app.filePath === '.' ? '工作区' : `工作区/${app.filePath}`;

  async function open(file: FileRow): Promise<void> {
    if (file.isDir) {
      await store.openDir(file.path ?? file.name);
      return;
    }
    if (!file.path) return;
    store.openFile(file.path);
  }

  return (
    <section className="view files-view">
      {editing && <div className="view-head split">
        <button className="btn ghost" onClick={() => store.closeMarkdown()}>← {editing.origin === 'memory' ? '返回记忆' : editing.origin === 'settings' ? '返回人格设定' : '返回文件列表'}</button>
        <span className="hint">工作区 / {editing.path}</span>
      </div>}
      <div className="view-head split">
        <div className="seg">
          {FILTERS.map((f) => (
            <button key={f.id} className={filter === f.id ? 'on' : ''} onClick={() => setFilter(f.id)}>
              {f.label} {counts[f.id] ?? 0}
            </button>
          ))}
        </div>
        <div style={{ display: 'flex', gap: 6, alignItems: 'center' }}>
          {load.loading && app.files.length > 0 && <Busy label="读取中" />}
          <Dropdown variant="standard" label="文件排序" value={order} choose={setOrder} items={[
            { value: 'default', label: '默认顺序' }, { value: 'name', label: '按名称' }, { value: 'size', label: '大文件优先' },
          ]} />
        </div>
        <PageActions>
          {isTauri() && <button className="icon-btn" title={folderLabel} aria-label={folderLabel}
            onClick={() => void workspaceFile(app.agentId, app.filePath, 'open_directory')}><Icon name="i-folder" /></button>}
          <RefreshAction loading={load.loading} refresh={() => store.refresh('files')} />
          <button className="btn primary" title={`上传到${directory}`} onClick={() => inputRef.current?.click()} disabled={!app.live || uploading}>
            <Icon name="i-plus" style={{ width: 12, height: 12, verticalAlign: -2 }} />
            {uploading ? '上传中…' : '上传文件'}
          </button>
          <ActionMenu label="目录操作">
            <button role="menuitem" onClick={() => void workspaceFile(app.agentId, app.filePath, 'copy_path')}>复制当前目录路径</button>
            <button role="menuitem" disabled={app.filePath === '.'} onClick={() => void store.openDir('.')}>返回工作区根目录</button>
            <button role="menuitemcheckbox" aria-checked={showHidden} onClick={() => setShowHidden(value => !value)}>
              {showHidden && <Icon name="i-check" />}显示隐藏文件{hiddenCount ? `（${hiddenCount}）` : ''}
            </button>
          </ActionMenu>
          <input
            ref={inputRef}
            type="file"
            hidden
            onChange={(e) => {
              const file = e.target.files?.[0];
              e.target.value = '';
              if (file) void store.uploadFile(file);
            }}
          />
        </PageActions>
      </div>

      <div className="files-bar">
        <button className="btn" aria-pressed={grid} onClick={() => setGrid(!grid)}>{grid ? '列表' : '网格'}</button>
        <span className="crumb">
          <button className="crumb-root" onClick={() => void store.openDir('.')}>
            <Icon name="i-folder" />
            工作区
          </button>
          {crumbs.map((c) => (
            <span key={c.path}>
              <span className="sp">/</span>
              <button className="crumb-seg" onClick={() => void store.openDir(c.path)}>
                {c.name}
              </button>
            </span>
          ))}
        </span>
        <span className="pill idle" style={{ height: 18, fontSize: 9.5 }}>
          {list.length} 项
        </span>
        <span className="pill idle" style={{ height: 18, fontSize: 9.5 }}>
          {formatBytes(totalSize)}
        </span>
      </div>

      {app.live && load.error && (
        <LoadError
          message={`目录读取失败：${load.error}`}
          retrying={load.loading}
          onRetry={() => store.refresh('files')}
        />
      )}

      <div className={`file-split ${current || editing ? 'selected' : ''} ${expanded ? 'expanded' : ''}`} ref={split}>
      <div className={`file-list ${grid ? 'file-grid' : ''}`}>
      {firstLoad ? (
        <div className="panel">
          <div className="panel-body" style={{ padding: 0 }}>
            <SkeletonRows rows={6} />
          </div>
        </div>
      ) : (
        <table className="ftable">
          <thead>
            <tr>
              <th>名称</th>
              <th>类型</th>
              <th>大小</th>
              <th>路径</th>
              <th>修改时间</th>
              <th />
            </tr>
          </thead>
          <tbody>
            {list.map((file) => {
              const downloading = app.pending[`file:download:${file.path}`];
              const label = `文件操作：${file.name}`;
              const actions = <>
                <button role="menuitem" onClick={() => void open(file)}>{file.isDir ? '进入目录' : '预览'}</button>
                {app.live && !file.isDir && file.path && editable(file.path) && <button role="menuitem" onClick={() => store.editMarkdown(file.path!)}>编辑</button>}
                {!file.isDir && <button role="menuitem" disabled={!file.path} onClick={() => store.attachFile(file)}>添加到对话</button>}
                {isTauri() && file.path && <button role="menuitem" onClick={() => void workspaceFile(app.agentId,
                  file.path!, file.isDir ? 'open_directory' : 'reveal_file')}>{file.isDir ? folderLabel : `在 ${finder} 中显示`}</button>}
                <button role="menuitem" onClick={() => void workspaceFile(app.agentId, file.path ?? file.name, 'copy_path')}>复制路径</button>
                {!file.isDir && <button role="menuitem" disabled={!file.path || downloading}
                  onClick={() => file.path && void store.downloadFile(file.path)}>下载</button>}
              </>;
              return (
                <ContextTarget key={file.path ?? file.name} label={label} menu={actions}><tr aria-selected={!!current && file.path === current.path}>
                  <td>
                    <button className="fname" data-context-target title={file.name} onClick={() => void open(file)} onDoubleClick={() => { if (!file.isDir) expand(true); }}>
                      {grid ? <Thumbnail file={file} agent={app.agentId} /> :
                      <Icon name={TYPE_ICON[file.type] ?? 'i-file'} />}
                      <b>{file.name}</b>
                    </button>
                  </td>
                  <td>
                    <span className="tag">{TYPE_LABEL[file.type] ?? file.type}</span>
                  </td>
                  <td className="fsize">{file.size}</td>
                  <td>
                    <span className="fsrc">{file.source}</span>
                  </td>
                  <td className="fsize">{file.time}</td>
                  <td>
                    <span className="f-act">
                      <ActionMenu label={label}>{actions}</ActionMenu>
                    </span>
                  </td>
                </tr></ContextTarget>
              );
            })}
          </tbody>
        </table>
      )}

      {!firstLoad && list.length === 0 && (app.pageQuery.trim() ? (
        <Empty icon="i-folder" title="没有匹配的文件" hint="请调整搜索词或文件类型。"
          action={<button className="btn" onClick={() => store.setPageQuery('')}>清空搜索</button>} />
      ) : (
        <Empty
          icon="i-folder"
          title={
            filter !== 'all'
              ? '这个筛选下没有文件'
              : hiddenCount > 0
                ? `这个目录只有 ${hiddenCount} 个点文件`
                : app.filePath === '.'
                  ? '工作区是空的'
                  : '这个目录里没有文件'
          }
          hint={
            filter !== 'all'
              ? '切到「全部」看看其它类型。'
              : hiddenCount > 0
                ? '可在右上角目录操作中选择「显示隐藏文件」。'
                : '智能体的产出默认写在工作区里；也可以直接把文件拖进输入框作为上下文。'
          }
          action={
            filter !== 'all' ? (
              <button className="btn" onClick={() => setFilter('all')}>
                看全部
              </button>
            ) : hiddenCount > 0 ? (
              <button className="btn" onClick={() => setShowHidden(true)}>
                显示隐藏文件
              </button>
            ) : (
              <button className="btn" disabled={!app.live || uploading} onClick={() => inputRef.current?.click()}>
                上传一个文件
              </button>
            )
          }
        />
      ))}

      <div className="dropzone">
        <Icon name="i-clip" />
        上传到{directory}，单文件不超过 10 MiB，不覆盖同名文件。
      </div>

      </div>
      {(current || editing) && preview && <>
        <div className="file-divider" role="separator" aria-label="预览宽度" aria-orientation="vertical"
          onPointerDown={event => event.currentTarget.setPointerCapture(event.pointerId)}
          onPointerMove={event => {
            if (!event.currentTarget.hasPointerCapture(event.pointerId)) return;
            const rect = split.current!.getBoundingClientRect();
            resize(Math.max(35, Math.min(75, 100 * (rect.right - event.clientX) / rect.width)));
          }} onPointerUp={() => localStorage.setItem('files.preview.width', String(width))} />
        <aside className="file-viewer" aria-label={editing ? '文件编辑' : '文件预览'} style={{ width: `${width}%` }}>
          <div className="pv-tools"><b title={preview.path}>{preview.name}</b>
            {!editing && app.live && editable(preview.path) && <button onClick={() => store.editMarkdown(preview.path)}>编辑</button>}
            {!editing && current && <button onClick={() => store.attachFile(current)}>添加到对话</button>}
            <button className="icon-btn" aria-label={expanded ? '还原' : '放大'} onClick={() => expand(!expanded)}><Icon name={expanded ? 'i-restore' : 'i-expand'} /></button>
            <button className="icon-btn" aria-label={editing ? '关闭编辑' : '关闭预览'} onClick={() => editing ? store.closeMarkdown() : store.closePreview()}><Icon name="i-x" /></button>
          </div>
          {editing ? <Suspense fallback={<Busy label="正在打开编辑器" />}><MarkdownEditor key={`${app.agentId}:${editing.path}`} agent={app.agentId} path={editing.path} /></Suspense>
            : current && <Viewer key={preview.path} file={{ ...preview, revision: `${current.time}:${current.bytes}` }} agent={app.agentId}
            files={visible.flatMap(item => item.path && !item.isDir ? [{ path: item.path, revision: `${item.time}:${item.bytes}` }] : [])} />}
        </aside>
      </>}
      </div>
    </section>
  );
}

function crumbsOf(path: string): { name: string; path: string }[] {
  const parts = path.split('/').filter((p) => p && p !== '.');
  const out: { name: string; path: string }[] = [];
  let acc = '';
  for (const part of parts) {
    acc = acc ? `${acc}/${part}` : part;
    out.push({ name: part, path: acc });
  }
  return out;
}

function sizeOf(file: FileRow): number {
  const match = /^([\d.]+)\s*(B|KB|MB|GB|TB)$/i.exec(file.size.trim());
  if (!match) return 0;
  const value = Number(match[1]);
  const unit = match[2].toUpperCase();
  const scale: Record<string, number> = { B: 1, KB: 1024, MB: 1024 ** 2, GB: 1024 ** 3, TB: 1024 ** 4 };
  return Number.isFinite(value) ? value * (scale[unit] ?? 1) : 0;
}
