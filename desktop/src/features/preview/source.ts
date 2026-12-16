import { useEffect, useState } from 'react';
import { API } from '../../lib/api';
import { decode, detect, renderer } from './registry';
import { htmlPreview } from '../../lib/preview';
import type { Project } from '../project/model';

export const MiB = 1024 ** 2;
export const segment = MiB / 4;
export type Entry = { path: string; size: number; encrypted: boolean; compressed: number | null };
export type FileRef = { path: string; name: string; revision?: string };
export type Location = { agent: string; path: string; entry?: string; password?: string; container?: string };

export function useResource<T>(load: (signal: AbortSignal) => Promise<T>, dependencies: unknown[]) {
  const [state, set] = useState<{ value?: T; error?: string }>({});
  useEffect(() => {
    const request = new AbortController();
    set({});
    load(request.signal).then(value => {
      if (!request.signal.aborted) set({ value });
    }).catch(reason => {
      if (!request.signal.aborted) set({ error: reason instanceof Error ? reason.message : '读取失败' });
    });
    return () => request.abort();
  }, dependencies);
  return state;
}

export function useBlob(bytes?: Uint8Array, type = '') {
  const [url, setUrl] = useState('');
  useEffect(() => {
    if (!bytes) return;
    const next = URL.createObjectURL(new Blob([new Uint8Array(bytes)], { type }));
    setUrl(next);
    return () => URL.revokeObjectURL(next);
  }, [bytes, type]);
  return url;
}

export function fileSource(location: Location, signal: AbortSignal) {
  const { agent, ...body } = location;
  const archive = body.entry ? { ...body, container: body.entry, entry: undefined } : body;
  let cached: Uint8Array | undefined;
  async function range(offset: number, length: number) {
    if (body.entry) {
      cached ??= await API.previewBytes(agent, { ...body, action: 'read' }, signal);
      return cached.subarray(offset, offset + length);
    }
    const result = new Uint8Array(length);
    for (let start = 0; start < length; start += MiB) {
      const count = Math.min(MiB, length - start);
      const chunk = await API.previewBytes(agent, { ...body, action: 'read', offset: offset + start, length: count }, signal);
      if (chunk.length !== count) throw new Error('文件已变化，请刷新后重试');
      result.set(chunk, start);
    }
    return result;
  }
  return {
    range,
    async size() {
      if (body.entry) {
        cached ??= await API.previewBytes(agent, { ...body, action: 'read' }, signal);
        return cached.length;
      }
      const stat = await API.preview<{ path: string; size: number }>(agent, { ...body, action: 'stat' }, signal);
      if (stat.path !== body.path || !Number.isSafeInteger(stat.size) || stat.size < 0) throw new Error('文件响应与请求不匹配');
      return stat.size;
    },
    list: () => API.preview<{ items: Entry[]; total: number }>(agent, { ...archive, action: 'list' }, signal),
    member: (entry: string) => API.previewBytes(agent, { ...archive, entry, action: 'read' }, signal),
    thumbnail: () => API.previewBytes(agent, { ...body, action: 'thumbnail' }, signal),
    sheet: (sheet: number, offset: number) => API.preview<{ names: string[]; total: number; width: number; rows: string[][] }>(
      agent, { ...body, action: 'sheet', sheet, offset }, signal),
  };
}

export type Content = { kind: ReturnType<typeof renderer>; text?: string; html?: string; bytes?: Uint8Array; size?: number; start?: number; related?: string[]; warnings?: string[] };

export async function loadProject(project: Project, path: string, files: { path: string }[], signal: AbortSignal): Promise<Content> {
  const kind = renderer(path);
  if (kind === 'image' || kind === 'pdf') {
    const bytes = /\.svg$/i.test(path) ? new TextEncoder().encode(await project.call<string>('read', path))
      : Uint8Array.from(atob(await project.call<string>('media', path)), character => character.charCodeAt(0));
    return { kind, bytes };
  }
  if (['document', 'archive', 'sheet', 'audio', 'video'].includes(kind)) throw Error('请在项目所在文件夹中打开此格式');
  const text = await project.call<string>('read', path);
  const size = new TextEncoder().encode(text).length;
  if (kind !== 'html') return { kind: kind === 'file' ? 'text' : kind, text, size };
  const warnings: string[] = [];
  let remaining = 6 * MiB;
  const html = await htmlPreview(text, path, files, async resource => {
    signal.throwIfAborted();
    const ext = resource.split('.').pop()!.toLowerCase();
    const binary = !['js', 'mjs', 'css', 'svg'].includes(ext);
    const content = await project.call<string>(binary ? 'media' : 'read', resource);
    remaining -= new Blob([content]).size;
    if (remaining < 0) throw Error('关联文件超过 6 MiB');
    const mime = ext === 'svg' ? 'svg+xml' : ext === 'jpg' ? 'jpeg' : ext;
    return { path: resource, content, encoding: binary ? 'base64' : 'utf8', mime_type: `image/${mime}` };
  }, project.info.trusted, warnings);
  return { kind, text, size, html, warnings: warnings.slice(0, 12) };
}

export async function load(location: Location, files: { path: string }[], signal: AbortSignal,
  interactive: boolean, offset: number, encoding: string): Promise<Content> {
  const name = location.entry ?? location.path;
  const source = fileSource(location, signal);
  let kind: Content['kind'] = renderer(name);
  let remaining = 6 * MiB;
  const related = new Set<string>();
  const warnings: string[] = [];
  async function read(path: string) {
    const result = await API.fileContent(path, location.agent, signal);
    if (result.path !== path || typeof result.content !== 'string') throw new Error('文件响应与请求不匹配');
    remaining -= new Blob([result.content]).size;
    if (remaining < 0) throw new Error('关联文件超过 6 MiB');
    related.add(path);
    return result;
  }
  if (kind === 'file') {
    const head = await source.range(0, Math.min(512, await source.size()));
    kind = detect(name, head);
    if (kind === 'file') return { kind, text: Array.from(head, byte => byte.toString(16).padStart(2, '0')).join(' ').match(/.{1,48}/g)?.join('\n') };
  }
  if (kind === 'archive' || kind === 'document' || kind === 'sheet') return { kind };
  if (['image', 'audio', 'video', 'pdf'].includes(kind)) {
    if (/\.tiff?$/i.test(name)) return { kind, bytes: await source.thumbnail() };
    const size = await source.size();
    if (size > (kind === 'video' || kind === 'audio' ? 96 : 32) * MiB) throw new Error('文件过大，请使用系统应用打开');
    return { kind, bytes: await source.range(0, size) };
  }
  const size = await source.size();
  const limit = size <= 2 * MiB ? size : segment;
  const start = offset < 0 ? Math.max(0, size - limit) : offset >= size || size <= limit ? 0 : offset;
  const bytes = await source.range(start, Math.min(size - start, limit));
  const text = decode(bytes, encoding || (size > limit ? 'utf-8' : ''));
  if (size > limit) kind = 'text';
  const html = kind === 'html' ? await htmlPreview(text, name, files, read, interactive, warnings) : undefined;
  return { kind, text, html, size, start, related: [...related], warnings: warnings.slice(0, 12) };
}
