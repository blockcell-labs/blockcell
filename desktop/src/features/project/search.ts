import { useEffect, useMemo, useState } from 'react';
import { Channel } from '@tauri-apps/api/core';
import type { Project } from './model';

export type SearchKind = 'names' | 'content' | 'symbols';
export interface SearchFilters { directory?: string; include?: string; exclude?: string; whole?: boolean; request?: number; recent?: string[] }
export interface Hit { path: string; folder: boolean; line?: number; snippet?: string; column?: number; length?: number; offset?: number; symbol?: string }
export interface SearchResults { items: Hit[]; limited?: boolean; error?: string; pending?: boolean }
interface Index { items: { path: string; symbols: { name: string; line: number; column: number }[] }[]; limited?: boolean }

export function useProjectSearch(project: Project | undefined, query: string | undefined) {
  const [results, set] = useState<SearchResults>();
  useEffect(() => {
    set(undefined);
    if (!project || query === undefined) return;
    let active = true;
    const timer = setTimeout(() => {
      project.call<SearchResults>('names', query, { filters: { recent: project.recentFiles } })
        .then(value => { if (active) set(value); })
        .catch(error => { if (active) set({ items: [], error: String(error) }); });
    }, 250);
    return () => { active = false; clearTimeout(timer); };
  }, [project, query, project?.treeVersion]);
  return results;
}

let sequence = 0;

export function useSearchPanel(project: Project, term: string, mode: string, filters: SearchFilters) {
  const { kind, cache } = project.search;
  const query = kind === 'symbols' ? '' : term;
  const key = JSON.stringify([project.treeVersion, kind, query, mode, filters, kind === 'names' && project.recentFiles]);
  const [response, set] = useState<{ key: string; results: SearchResults }>();
  const saved = cache.get(kind);
  const current = saved?.key === key ? saved.results : response?.key === key ? response.results : undefined;
  useEffect(() => {
    if ((!query && kind !== 'symbols') || cache.get(kind)?.key === key) return;
    let active = true, running = false;
    const request = ++sequence;
    const timer = setTimeout(async () => {
      running = true;
      const options = { ...filters, request, recent: kind === 'names' ? project.recentFiles : undefined };
      try {
        let results: SearchResults;
        if (kind === 'symbols') {
          const index = await project.call<Index>('code_index', '', { filters: options });
          results = { limited: index.limited, items: index.items.flatMap(file => file.symbols.map(symbol => ({
            path: file.path, folder: false, symbol: symbol.name, line: symbol.line, column: symbol.column, length: symbol.name.length,
          }))) };
        } else {
          const items: Hit[] = [];
          const progress = kind === 'content' ? new Channel<Hit[]>(batch => {
            if (!running || !active) return;
            items.push(...batch);
            set({ key, results: { items: [...items], pending: true } });
          }) : undefined;
          results = await project.call<SearchResults>(kind === 'names' ? 'names' : 'search', query, { filters: options, base: mode, progress });
        }
        if (!active) return;
        cache.set(kind, { key, results });
        set({ key, results });
      } catch (reason) {
        if (active) set({ key, results: { items: [], error: String(reason) } });
      } finally { running = false; }
    }, 180);
    return () => {
      active = false; clearTimeout(timer);
      if (running) void project.call('cancel_search', '', { filters: { request } }).catch(() => undefined);
    };
  }, [project, cache, key, kind, query, mode, filters]);
  return useMemo(() => {
    if (kind !== 'symbols' || !current) return current;
    const needle = term.toLowerCase();
    const items = current.items.filter(hit => hit.symbol?.toLowerCase().includes(needle));
    return { ...current, items: items.slice(0, 100), limited: current.limited || items.length > 100 };
  }, [kind, current, term]);
}
