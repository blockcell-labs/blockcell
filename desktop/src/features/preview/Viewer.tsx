import { Dropdown } from '../../components/Dropdown';
import { ActionMenu } from '../../components/page-actions';
import { CopyButton } from '../../components/CopyButton';
import { HtmlFrame } from './HtmlFrame';
import { Component, lazy, Suspense, useEffect, useMemo, useRef, useState, type ReactNode } from 'react';
import { Icon } from '../../components/icons';
import { Markdown } from '../../components/markdown';
import { folderLabel, workspaceFile } from '../../lib/native-files';
import { dirOf, formatBytes } from '../../lib/format';
import { copyText } from '../../lib/clipboard';
import { store } from '../../lib/store';
import { isTauri } from '../../lib/tauri';
import { redact } from '../../lib/approval';
import { renderer } from './registry';
import { PreviewImage } from './PreviewImage';
import { load, loadProject, MiB, segment, useBlob, useResource, type Content, type FileRef, type Location } from './source';
import type { Project } from '../project/model';
import { pathAction } from '../project/Workbench';
import './preview.css';

const Pdf = lazy(() => import('./Pdf'));
const Workbook = lazy(() => import('./Workbook'));
const Package = lazy(() => import('./Package'));
const Code = lazy(() => import('./Code'));
type Props = { file: FileRef; agent: string; files: { path: string }[]; output?: boolean; member?: Location; revealChat?: () => void; project?: Project; initialScroll?: number };

class PreviewBoundary extends Component<{ children: ReactNode }> {
  state = { failed: false };
  static getDerivedStateFromError() { return { failed: true }; }
  render() {
    return this.state.failed ? <div role="alert" className="insp-empty">查看器未能显示此文件，请刷新或用系统应用打开。</div> : this.props.children;
  }
}

export function Viewer({ file, files, agent, output = false, member, revealChat, project, initialScroll }: Props) {
  const restore = useRef(initialScroll);
  const [width, setWidth] = useState('');
  const [interactive, setInteractive] = useState(output && (!project || project.info.trusted));
  const [source, showSource] = useState(false);
  const [codeTools, setCodeTools] = useState<HTMLDivElement | null>(null);
  const [refresh, reload] = useState(0);
  const [offset, seek] = useState(0);
  const [encoding, setEncoding] = useState('');
  const [interacted, setInteracted] = useState(false);
  const revision = renderer(file.path) === 'html' ? JSON.stringify(files.filter(item => item.path === file.path ||
    /\.(css|m?js|png|jpe?g|gif|webp|svg|bmp)$/i.test(item.path)).map(item => [item.path, 'revision' in item ? item.revision : null])) : file.revision;
  const [loaded, setLoaded] = useState(revision);
  useEffect(() => { if (!interacted) setLoaded(revision); }, [revision, interacted]);
  const location = useMemo(() => member ?? { agent, path: file.path },
    [agent, file.path, member?.path, member?.entry, member?.container, member?.password]);
  const { value, error } = useResource(signal => project ? loadProject(project, file.path, files, signal)
    : load(location, files, signal, interactive, offset, encoding), [location, project, loaded, refresh, interactive, offset, encoding]);
  const refreshFile = () => { setInteracted(false); setLoaded(revision); reload(value => value + 1); };
  useEffect(() => {
    if (output && interacted && store.output.active === file.path) {
      store.output.pinnedSelection = true;
      store.output.automatic = undefined;
    }
  }, [output, interacted, file.path]);
  const text = value?.text === undefined ? undefined : /(^|\/)\.env(\.|$)/i.test(file.path)
    ? redact(value.text).replace(/^(\s*[^#\s=]+\s*=).*$/gm, '$1••••••') : value.text;
  const canSwitch = value && ['html', 'markdown', 'json', 'csv'].includes(value.kind);
  const canOpenBrowser = output && !member && renderer(file.path) === 'html' && (!project || project.info.trusted)
    && isTauri() && navigator.platform.includes('Mac');
  function openBrowser() {
    if (project) void project.call('open_document', file.path).catch(error => store.toast(String(error)));
    else void workspaceFile(agent, file.path, 'open_document');
  }
  const start = value?.start ?? 0;
  return <div className="preview-engine">
    <div className="output-actions">
      {output && <div className="code-tools" ref={setCodeTools} />}
      {canSwitch && <><button aria-pressed={!source} onClick={() => showSource(false)}>{value.kind === 'markdown' ? '渲染' : '预览'}</button>
        <button aria-pressed={source} onClick={() => showSource(true)}>源码</button></>}
      {output && value?.kind === 'html' && !source && <Dropdown label="预览尺寸" value={width} choose={setWidth} items={[
        { value: '', label: '自适应' }, { value: '1280', label: '桌面', detail: '1280 px' },
        { value: '768', label: '平板', detail: '768 px' }, { value: '390', label: '手机', detail: '390 px' },
      ]} />}
      {value?.kind === 'html' && !member && !output && <button aria-pressed={interactive} onClick={() => setInteractive(!interactive)}>{interactive ? '停止交互' : '启用交互'}</button>}
      {!project && text !== undefined && value?.kind !== 'file' && (!canSwitch || source || !output || value?.kind === 'csv') && <Dropdown label="文本编码" icon={output ? 'i-globe' : undefined} value={encoding} choose={setEncoding} items={[
        { value: '', label: '自动编码' }, { value: 'utf-8', label: 'UTF-8' }, { value: 'gb18030', label: 'GB18030' },
        { value: 'big5', label: 'Big5' }, { value: 'utf-16le', label: 'UTF-16 LE' }, { value: 'utf-16be', label: 'UTF-16 BE' },
        { value: 'windows-1252', label: 'Windows-1252' },
      ]} />}
      <div className="spacer" />
      <button data-tip="刷新预览" aria-label="刷新预览" onClick={refreshFile}><Icon name="i-refresh" /></button>
      {canOpenBrowser && <button data-tip="打开默认浏览器" aria-label="打开默认浏览器" onClick={openBrowser}><Icon name="i-globe" /></button>}
      {text !== undefined && (!output || source || !canSwitch) && <CopyButton text={text} label={output ? '复制源码' : '复制正文'} />}
      {project ? <button data-tip={folderLabel} aria-label={folderLabel} onClick={() => void pathAction(project, file.path, 'reveal')}><Icon name="i-folder" /></button>
        : !member && <><button data-tip="下载文件" aria-label="下载文件" onClick={() => void store.downloadFile(file.path)}><Icon name="i-download" /></button>
        <button data-tip={folderLabel} aria-label={folderLabel} onClick={() => void workspaceFile(agent, dirOf(file.path), 'open_directory')}><Icon name="i-folder" /></button></>}
      {output && <ActionMenu label="更多产出操作">
        {text !== undefined && canSwitch && !source && <button role="menuitem" onClick={() => void copyText(text, '源码')}>复制源码</button>}
        <button role="menuitem" onClick={() => void copyText(file.path, '相对路径')}>复制相对路径</button>
        {value?.related?.map(path => <button key={path} role="menuitem" onClick={() => void store.downloadFile(path)}>下载关联文件 · {path}</button>)}
      </ActionMenu>}
    </div>
    {loaded !== revision && <button className="btn" onClick={refreshFile}>文件已更新 · 刷新预览</button>}
    {value?.size !== undefined && value.size > 2 * MiB && <div className="pv-tools">
      <button disabled={!start} onClick={() => seek(Math.max(0, start - segment))}>上一段</button>
      {formatBytes(start)} / {formatBytes(value.size)}
      <button disabled={start + segment >= value.size} onClick={() => seek(start + segment)}>下一段</button>
      <button onClick={() => seek(-1)}>末尾</button>
    </div>}
    {error ? <div className="insp-empty" role="alert">无法预览：{error} <button className="btn" onClick={refreshFile}>重试</button></div>
      : !value ? <div className="insp-empty" role="status">正在读取文件…</div> : <PreviewBoundary key={refresh}><Suspense fallback={<div className="insp-empty">加载查看器…</div>}>
        {value.kind === 'html' && <HtmlFrame content={value} name={file.name} width={width} hidden={source} interactive={interactive} onInteraction={setInteracted} revealChat={revealChat} />}
        {source && canSwitch ? <Code text={text ?? ''} name={file.name} toolbar={codeTools} /> :
          value.kind === 'html' ? null : value.kind === 'markdown' ? <div className="output-content" ref={node => {
            if (node && restore.current !== undefined) {
              node.scrollTop = restore.current;
              restore.current = undefined;
            }
          }}><Markdown text={text ?? ''} preview /></div> :
          value.kind === 'pdf' ? <Pdf bytes={value.bytes!} /> :
          value.kind === 'sheet' || value.kind === 'csv' ? <Workbook location={location} text={text} /> :
          value.kind === 'archive' || value.kind === 'document' ? <Package location={location} documentMode={value.kind === 'document'} /> :
          value.bytes ? <Media content={value} name={file.name} path={member ? undefined : file.path} project={project} agent={agent} /> : <>
            {value.kind === 'file' && <div className="pv-tools">暂不支持直接预览 · 仅显示前 512 字节</div>}
            <Code text={text ?? ''} name={file.name} json={value.kind === 'json'} toolbar={codeTools} />
          </>}
      </Suspense></PreviewBoundary>}
    {output && <footer className="output-info"><span data-tip={file.path}>{file.name}</span>
      {value?.size !== undefined ? formatBytes(value.size) : value?.bytes && formatBytes(value.bytes.length)}
      {loaded !== revision && <b>有更新</b>}</footer>}
  </div>;
}

function Media({ content, name, path, project, agent }: { content: Content; name: string; path?: string; project?: Project; agent: string }) {
  const [scale, zoom] = useState<number>();
  const image = useRef<HTMLImageElement>(null);
  const drag = useRef<{ left: number; top: number } | null>(null);
  const [angle, rotate] = useState(0);
  const [dimensions, setDimensions] = useState('');
  const [failed, fail] = useState(false);
  const url = useBlob(content.bytes, mediaTypes[name.split('.').pop()!.toLowerCase()] ?? '');
  if (!url) return null;
  if (failed) return <div className="insp-empty">当前系统无法解码此文件，请使用系统应用打开。</div>;
  if (content.kind !== 'image') {
    const Player = content.kind === 'audio' ? 'audio' : 'video';
    return <Player controls preload="metadata" src={url} onError={() => fail(true)} />;
  }
  const change = (factor: number) => {
    const node = image.current;
    if (!node?.naturalWidth) return;
    zoom(Math.min(8, Math.max(.02, (scale ?? node.clientWidth / node.naturalWidth) * factor)));
  };
  return <><div className="pv-tools"><button aria-label="缩小图片" data-tip="缩小图片" onClick={() => change(.8)}>−</button>
    <button data-tip="适应窗口" onClick={() => { zoom(undefined); rotate(0); }}>{scale ? `${Math.round(scale * 100)}%` : '适应'}</button>
    <button aria-label="放大图片" data-tip="放大图片" onClick={() => change(1.25)}>＋</button>
    <button onClick={() => zoom(1)}>原始尺寸</button>
    <button onClick={() => rotate(angle + 90)}>旋转</button>{dimensions}{/\.tiff?$/i.test(name) && ' · 缩略图'}</div>
    <div className="pv-image" onWheel={event => { if (event.deltaY) change(event.deltaY > 0 ? .9 : 1 / .9); }}
      onPointerDown={event => {
        if (event.button !== 0) return;
        event.currentTarget.setPointerCapture(event.pointerId);
        drag.current = { left: event.currentTarget.scrollLeft + event.clientX, top: event.currentTarget.scrollTop + event.clientY };
      }} onLostPointerCapture={() => { drag.current = null; }} onPointerMove={event => {
        if (drag.current) event.currentTarget.scrollTo(drag.current.left - event.clientX, drag.current.top - event.clientY);
      }}>
      <PreviewImage imageRef={image} name={name} path={path} project={project} agent={agent}
        className="file-image" draggable={false} alt={name} src={url} onError={() => fail(true)} style={{ width: scale ? scale * (image.current?.naturalWidth ?? 0) : undefined, maxWidth: scale ? 'none' : '100%', maxHeight: scale ? 'none' : '100%', transform: `rotate(${angle}deg)` }}
        onLoad={({ currentTarget }) => setDimensions(`${currentTarget.naturalWidth} × ${currentTarget.naturalHeight}`)} />
    </div></>;
}

const mediaTypes: Record<string, string> = {
  svg: 'image/svg+xml', wav: 'audio/wav', mp3: 'audio/mpeg', flac: 'audio/flac', ogg: 'audio/ogg',
  opus: 'audio/ogg', m4a: 'audio/mp4', aac: 'audio/aac', mov: 'video/quicktime', mp4: 'video/mp4',
  webm: 'video/webm', m4v: 'video/mp4', ogv: 'video/ogg', mkv: 'video/x-matroska',
};
