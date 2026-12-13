import { useMemo, useRef, useState } from 'react';
import { Icon, type IconName } from '../components/icons';
import { Busy, Empty, LoadError, Modal, SkeletonRows } from '../components/ui';
import { store, useApp } from '../lib/store';
import { copyText } from '../lib/clipboard';
import { formatBytes } from '../lib/format';
import type { FileRow } from '../lib/fixtures';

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
  code: '脚本',
  dir: '目录',
  other: '其它',
};

const FILTERS = [
  { id: 'all', label: '全部' },
  { id: 'dir', label: '目录' },
  { id: 'doc', label: '文档' },
  { id: 'sheet', label: '表格' },
  { id: 'code', label: '脚本' },
] as const;

const PREVIEWABLE = /\.(txt|md|log|csv|jsonl?|yaml|yml|toml|xml|html|css|jsx?|tsx?|py|rs|sh|rhai|png|jpe?g|gif|webp|bmp)$/i;

export function FilesView() {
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
  const totalSize = app.files.reduce((n, f) => n + sizeOf(f), 0);

  async function open(file: FileRow): Promise<void> {
    if (file.isDir) {
      await store.openDir(file.path ?? file.name);
      return;
    }
    if (!file.path) return;
    if (PREVIEWABLE.test(file.name) && (file.bytes ?? 0) <= 10 * 1024 * 1024) await store.openFile(file.path);
    else store.toast('此文件较大或格式不支持预览，请使用右侧下载按钮');
  }

  return (
    <section className="view">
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
          <select className="set-select" aria-label="文件排序" value={order} onChange={event => setOrder(event.target.value)}>
            <option value="default">默认顺序</option><option value="name">按名称</option><option value="size">大文件优先</option>
          </select>
          <button className="btn" onClick={() => store.refresh('files')} disabled={load.loading}>
            <Icon name="i-refresh" style={{ width: 12, height: 12, verticalAlign: -2 }} /> 刷新
          </button>
          <button className="btn" onClick={() => inputRef.current?.click()} disabled={!app.live || uploading}>
            <Icon name="i-plus" style={{ width: 12, height: 12, verticalAlign: -2 }} />
            {uploading ? '上传中…' : '上传文件'}
          </button>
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
        </div>
      </div>

      <div className="files-bar">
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
          {app.files.length} 项
        </span>
        <span className="pill idle" style={{ height: 18, fontSize: 9.5 }}>
          {formatBytes(totalSize)}
        </span>
        <button
          className={`btn ghost${showHidden ? ' on' : ''}`}
          style={{ height: 22, fontSize: 10.5 }}
          title={hiddenCount > 0 ? `还有 ${hiddenCount} 个点文件被藏起来` : '这个目录没有点文件'}
          onClick={() => setShowHidden((v) => !v)}
        >
          <Icon name="i-eye" style={{ width: 11, height: 11, verticalAlign: -1 }} />
          {showHidden ? '隐藏点文件' : `显示点文件${hiddenCount > 0 ? `（${hiddenCount}）` : ''}`}
        </button>
      </div>

      {app.live && load.error && (
        <LoadError
          message={`目录读取失败：${load.error}`}
          retrying={load.loading}
          onRetry={() => store.refresh('files')}
        />
      )}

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
              const opening = app.pending[`file:open:${file.path}`];
              const downloading = app.pending[`file:download:${file.path}`];
              return (
                <tr key={file.path ?? file.name}>
                  <td>
                    <button className="fname" onClick={() => void open(file)}>
                      <Icon name={TYPE_ICON[file.type] ?? 'i-file'} />
                      <b>{file.name}</b>
                      {opening && <i className="spin" />}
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
                      <button
                        className="icon-btn"
                        title="复制路径"
                        onClick={() => void copyText(file.path ?? file.name, '路径')}
                      >
                        <Icon name="i-clip" />
                      </button>
                      {!file.isDir && (
                        <button
                          className="icon-btn"
                          title="下载"
                          disabled={downloading}
                          onClick={() => file.path && void store.downloadFile(file.path)}
                        >
                          <Icon name={downloading ? 'i-refresh' : 'i-ext'} />
                        </button>
                      )}
                      {file.isDir && (
                        <button
                          className="icon-btn"
                          title="进入目录"
                          onClick={() => file.path && void store.openDir(file.path)}
                        >
                          <Icon name="i-chev-r" />
                        </button>
                      )}
                    </span>
                  </td>
                </tr>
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
                ? '点右上「显示点文件」就能看到 .DS_Store、.system_events.json 这些。'
                : '智能体的产出默认写在工作区里；也可以直接把文件拖进输入框作为上下文。'
          }
          action={
            filter !== 'all' ? (
              <button className="btn" onClick={() => setFilter('all')}>
                看全部
              </button>
            ) : hiddenCount > 0 ? (
              <button className="btn" onClick={() => setShowHidden(true)}>
                显示点文件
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
        上传到当前智能体工作区，单文件不超过 10 MiB，不覆盖同名文件。聊天附件在发送时上传。
      </div>

      {preview && (
        <Modal
          title={preview.name}
          sub={preview.path}
          onClose={() => store.closePreview()}
          width={720}
          footer={
            <>
              <span className="spacer" />
              {preview.text !== undefined && <button className="btn" onClick={() => void copyText(preview.text ?? '', '正文')}>复制正文</button>}
              <button className="btn" onClick={() => void copyText(preview.path, '路径')}>
                复制路径
              </button>
              <button className="btn primary" onClick={() => void store.downloadFile(preview.path)}>
                下载
              </button>
              <button className="btn" onClick={() => store.closePreview()}>
                关闭
              </button>
            </>
          }
        >
          {preview.image ? <img className="file-image" alt={preview.name} src={preview.image} />
            : <pre className="file-pre">{preview.text}</pre>}
        </Modal>
      )}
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
