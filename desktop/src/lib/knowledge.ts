import { api } from './api';
import type { ContextRef } from './types';

export type Entry = { path: string; folder: boolean; stamp: string };
export type SaveRequest = { agent: string; name: string; text: string };

export function library<T>(agent: string, action: string, fields: Record<string, unknown> = {}, signal?: AbortSignal) {
  return api<T>(`/v1/knowledge/documents?agent=${encodeURIComponent(agent)}`, {
    method: 'POST', body: { ...fields, action }, signal, timeoutMs: 30000,
  });
}

export function reference(entry?: Pick<Entry, 'path' | 'folder'>): ContextRef {
  const scope = !entry ? 'all' : entry.folder ? 'folder' : 'file';
  return { id: `knowledge:${scope}:${entry?.path ?? ''}`, kind: 'knowledge', scope,
    path: entry?.path, name: entry?.path ?? '整个知识库', icon: 'i-book' };
}

export function saveToLibrary(detail: SaveRequest) {
  window.dispatchEvent(new CustomEvent('knowledge-save', {detail}));
}
