import { useEffect, useRef, useState } from 'react';
import { API } from '../../lib/api';
import { formatBytes } from '../../lib/format';
import { store } from '../../lib/store';
import { copyText } from '../../lib/clipboard';
import { decode, renderer } from './registry';
import { fileSource, MiB, useResource, type Entry, type Location } from './source';
import { Viewer } from './Viewer';
import { Dropdown } from '../../components/Dropdown';

type Props = { location: Location; documentMode: boolean };

export default function Package({ location, documentMode }: Props) {
  const { value, error } = useResource(signal => fileSource(location, signal).list(), [location]);
  if (!value) return <div className="insp-empty">{error || '正在读取目录…'}</div>;
  return documentMode ? <DocumentView location={location} items={value.items} /> :
    <Archive location={location} items={value.items} total={value.total} />;
}

function parse(bytes: Uint8Array) {
  if (bytes.length > 6 * MiB) throw new Error('章节超过 6 MiB');
  const source = decode(bytes);
  if (/<!ENTITY/i.test(source)) throw new Error('不支持包含自定义实体的文档');
  const xml = new DOMParser().parseFromString(source, 'application/xml');
  if (xml.querySelector('parsererror')) throw new Error('文档结构无法解析');
  return xml;
}

function DocumentView({ location, items }: { location: Location; items: Entry[] }) {
  const [page, turn] = useState(0);
  const name = location.entry ?? location.path;
  const { value: pages, error } = useResource(async signal => {
    const source = fileSource(location, signal);
    const paths = items.filter(item => item.size <= 6 * MiB).map(item => item.path);
    if (/\.epub$/i.test(name)) {
      const container = parse(await source.member('META-INF/container.xml'));
      const root = container.querySelector('rootfile')?.getAttribute('full-path');
      if (!root || !paths.includes(root)) throw new Error('找不到电子书目录');
      const manifest = parse(await source.member(root));
      const chapters = new Map(Array.from(manifest.querySelectorAll('item'), node => [node.id, node.getAttribute('href')]));
      return Array.from(manifest.querySelectorAll('itemref'), node => {
        const href = chapters.get(node.getAttribute('idref') ?? '');
        return href ? decodeURIComponent(new URL(href, `https://book.invalid/${root}`).pathname.slice(1)) : '';
      }).filter(path => paths.includes(path));
    }
    const pattern = /\.pptx$/i.test(name) ? /^ppt\/slides\/slide\d+\.xml$/ : /\.docx$/i.test(name) ? /^word\/document\.xml$/ : /^content\.xml$/;
    return paths.filter(path => pattern.test(path)).sort((left, right) => left.localeCompare(right, 'en', { numeric: true }));
  }, [location, items]);
  const { value, error: detail } = useResource(async signal => {
    if (!pages?.[page]) return;
    const xml = parse(await fileSource(location, signal).member(pages[page]));
    xml.querySelectorAll('script,style,head').forEach(node => node.remove());
    const paragraphs = Array.from(xml.getElementsByTagName('*')).filter(node => /^(p|h[1-6]?|pre|li)$/.test(node.localName));
    let remaining = 1000000;
    const lines: string[] = [];
    for (const paragraph of paragraphs) {
      const line = paragraph.textContent?.trim();
      if (!line) continue;
      remaining -= line.length;
      if (remaining < 0 || lines.length >= 10000) { lines.push('…已达文本预览上限'); break; }
      lines.push(line);
    }
    return lines.join('\n\n') || '本页没有可读取的文字';
  }, [location, pages, page]);
  if (!pages?.length) return <div className="insp-empty">{error || (pages ? '未找到可读章节，或内容超过限制' : '读取章节…')}</div>;
  return <><div className="pv-tools">文本预览 · 不含原始排版
    {pages.length > 1 && <><button disabled={!page} onClick={() => turn(page - 1)}>上一页</button>
      <Dropdown label="跳转章节" value={String(page)} choose={value => turn(Number(value))} searchable={pages.length > 8}
        items={pages.map((path, index) => ({ value: String(index), label: `${index + 1} / ${pages.length}`, detail: path.split('/').pop() }))} />
      <button disabled={page + 1 >= pages.length} onClick={() => turn(page + 1)}>下一页</button></>}
    <button disabled={!value} onClick={() => void copyText(value!, '正文')}>复制正文</button></div>
    <div key={page} className="output-content"><pre>{detail || value || '读取正文…'}</pre></div></>;
}

function Archive({ location, items, total }: { location: Location; items: Entry[]; total: number }) {
  const [prefix, setPrefix] = useState('');
  const [query, search] = useState('');
  const [password, unlock] = useState('');
  const [selected, select] = useState<Entry>();
  const [limit, show] = useState(200);
  const [busy, setBusy] = useState(false);
  const [directory, setDirectory] = useState('');
  const [error, fail] = useState('');
  const request = useRef<AbortController | null>(null);
  useEffect(() => {
    const controller = new AbortController();
    request.current = controller;
    return () => controller.abort();
  }, []);
  const folders = new Set<string>();
  const files: Entry[] = [];
  for (const item of items) {
    if (!item.path.startsWith(prefix)) continue;
    const relative = item.path.slice(prefix.length);
    if (query && !relative.toLowerCase().includes(query.toLowerCase())) continue;
    if (query || !relative.includes('/')) files.push(item);
    else folders.add(relative.split('/')[0]);
  }
  function navigate(path: string) { setPrefix(path); search(''); select(undefined); show(200); }
  async function extract(entry?: string) {
    const signal = request.current!.signal;
    const confirmed = await store.confirmDialog({ title: '提取到工作区？', danger: false, confirmLabel: '提取',
      body: `将「${entry || location.path}」提取到压缩包旁的新目录，不覆盖已有文件。仅提取普通文件，不会自动运行。` });
    if (!confirmed || signal.aborted) return;
    setBusy(true); fail(''); setDirectory('');
    try {
      const result = await API.preview<{ directory: string }>(location.agent,
        { action: 'extract', path: location.path, entry: entry || undefined, password: password || undefined }, signal);
      if (!signal.aborted) { setDirectory(result.directory); store.refresh('files'); }
    } catch (reason) { fail(reason instanceof Error ? reason.message : '提取失败'); }
    finally { setBusy(false); }
  }
  const nested = !!location.entry;
  return <><div className="pv-tools">
    {selected || prefix ? <button onClick={() => navigate(selected ? prefix : prefix.replace(/[^/]+\/$/, ''))}>← {selected ? '返回目录' : '上一级'}</button> : null}
    <span title={selected?.path || prefix}>{selected?.path || prefix || `${items.length} 项 · ${formatBytes(total)}`}</span>
    {!nested && <button disabled={busy || !items.length} onClick={() => void extract(selected?.path || prefix)}>
      {busy ? '提取中…' : selected ? '提取此文件' : prefix ? '提取此目录' : '全部提取'}</button>}
    {directory && <button onClick={() => { store.setView('files'); void store.openDir(directory); }}>打开提取目录</button>}
  </div>
  {error && <div role="alert" className="pv-tools">{error}</div>}
  {selected ? nested && ['archive','document'].includes(renderer(selected.path)) ? <div className="insp-empty">请先提取外层归档</div> :
    <Viewer agent={location.agent} files={[]} file={{ name: selected.path.split('/').pop()!, path: selected.path }}
      member={{ ...location, container: location.entry, entry: selected.path, password: password || undefined }} /> : <>
      <div className="pv-tools"><input type="search" placeholder="搜索压缩包" value={query} onChange={event => { search(event.target.value); show(200); }} />
        <small>{folders.size} 个目录 · {files.length} 个文件</small>
        {items.some(item => item.encrypted) && <input type="password" autoComplete="off" placeholder="ZIP 密码" value={password} onChange={event => unlock(event.target.value)} />}</div>
      <div className="pv-scroll pv-entries">{[...folders].slice(0, limit).map(folder => <button key={folder} onClick={() => navigate(prefix + folder + '/')}><b>{folder}/</b> ›</button>)}
        {files.slice(0, limit).map(item => <button key={item.path} onClick={() => select(item)}><span>{item.path.slice(prefix.length)}</span>
          <small>{item.encrypted && '加密 · '}{formatBytes(item.size)}</small></button>)}
        {!files.length && !folders.size && <div className="insp-empty">没有匹配的文件</div>}
        {Math.max(files.length, folders.size) > limit && <button onClick={() => show(limit + 200)}>显示更多</button>}
      </div></>}
  </>;
}
