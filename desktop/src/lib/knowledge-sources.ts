import type { KnowledgeSource } from './types';

export type SourceGroup = { path: string; label: string; hits: KnowledgeSource[]; cited: boolean };

export function groupSources(sources: KnowledgeSource[]): SourceGroup[] {
  const documents = new Map<string, SourceGroup>();
  for (const source of sources) {
    const { path, line } = source;
    let group = documents.get(path);
    if (!group) {
      const label = source.title?.trim() || path.split('/').pop()!.replace(/\.md$/i, '') || path;
      group = { path, label, hits: [], cited: false };
      documents.set(path, group);
    }
    group.cited ||= !!source.cited;
    const index = group.hits.findIndex(hit => hit.line === line);
    if (index < 0) group.hits.push(source);
    else if (source.cited && !group.hits[index].cited) group.hits[index] = source;
  }
  return [...documents.values()];
}

export function sourcePreview(groups: SourceGroup[], streaming: boolean, expanded: boolean) {
  return expanded ? groups : groups.slice(0, streaming ? 0 : 3);
}
