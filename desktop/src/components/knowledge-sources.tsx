import { useMemo, useRef, useState } from 'react';
import { groupSources, sourcePreview, type SourceGroup } from '../lib/knowledge-sources';
import type { KnowledgeSource } from '../lib/types';
import { Icon } from './icons';

type OpenSource = (source: KnowledgeSource) => void;

function SourceRow({ group, open, other }: { group: SourceGroup; open: OpenSource; other: boolean }) {
  const [expanded, setExpanded] = useState(false);
  const first = group.hits[0];
  return <div className="kb-source-group">
    <div className="kb-source-row">
      <button className="kb-source" title={`${group.path} · 第 ${first.line} 行`} onClick={() => open(first)}>
        <Icon name="i-book" /><span>{first.number ? `[${first.number}] ` : ''}{group.label}</span>
      </button>
      {other && <span>其他检索</span>}
      {group.hits.length > 1 && <button className="kb-source-toggle" aria-expanded={expanded} onClick={() => setExpanded(!expanded)}>
        {group.hits.length} 处命中<Icon name="i-chev-d" />
      </button>}
    </div>
    {expanded && <div className="kb-hit-list">{group.hits.map(hit =>
      <button key={hit.line} className="kb-hit" title={`${hit.path} · 第 ${hit.line} 行`} onClick={() => open(hit)}>
        <span>{hit.number ? `[${hit.number}] ` : ''}第 {hit.line} 行{hit.title && ` · ${hit.title}`}</span>
      </button>)}
    </div>}
  </div>;
}

export function KnowledgeSources({ sources, streaming = false, open }: {
  sources: KnowledgeSource[]; streaming?: boolean; open: OpenSource;
}) {
  const [expanded, setExpanded] = useState(false);
  const header = useRef<HTMLDivElement>(null);
  const groups = useMemo(() => groupSources(sources), [sources]);
  if (!groups.length) return null;
  const visible = sourcePreview(groups, streaming, expanded);
  const hidden = groups.length - visible.length;
  const cited = groups.some(group => group.cited);
  const title = `${streaming ? '已检索知识库' : '参考资料'} · ${groups.length} 篇`;
  const collapse = () => {
    setExpanded(false);
    header.current?.scrollIntoView({ block: 'nearest' });
  };
  return <div className="kb-sources">
    <div className="kb-source-row" ref={header}>
      {streaming ? <button className="kb-source-toggle" aria-expanded={expanded} onClick={() => setExpanded(!expanded)}>
        {title}<Icon name="i-chev-d" />
      </button> : <span>{title}</span>}
      {!streaming && expanded && groups.length > 3 && <button className="kb-source-toggle" aria-expanded onClick={collapse}>
        <Icon name="i-chev-d" />收起
      </button>}
    </div>
    {visible.map(group => <SourceRow key={group.path} group={group} open={open} other={cited && !group.cited} />)}
    {!streaming && hidden > 0 && <button className="kb-source-toggle" aria-expanded={false} onClick={() => setExpanded(true)}>
      <Icon name="i-chev-d" />展开其余 {hidden} 篇
    </button>}
    {expanded && groups.length > 3 && <button className="kb-source-toggle" aria-expanded onClick={collapse}>
      <Icon name="i-chev-d" />收起参考资料
    </button>}
  </div>;
}
