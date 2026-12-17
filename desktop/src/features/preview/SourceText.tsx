import { memo, useMemo, type ReactNode } from 'react';
import { syntaxRanges } from '../../lib/syntax';

type Props = { name: string; text: string; hits?: number[]; length?: number; current?: number };

export default memo(function SourceText({name, text, hits = [], length = 0, current = 0}: Props) {
  const ranges = useMemo(() => syntaxRanges(name, text), [name, text]);
  let offset = 0;
  let index = 0;
  function renderUntil(end: number) {
    const nodes: ReactNode[] = [];
    while (offset < end && index < ranges.length) {
      const {from, to, style} = ranges[index];
      if (from >= end) break;
      if (offset < from) nodes.push(text.slice(offset, from));
      const start = Math.max(offset, from);
      offset = Math.min(end, to);
      nodes.push(<span key={start} className={`syntax-${style}`}>{text.slice(start, offset)}</span>);
      if (offset === to) index++;
    }
    if (offset < end) nodes.push(text.slice(offset, end));
    offset = end;
    return nodes;
  }
  const content: ReactNode[] = [];
  hits.forEach((position, hit) => {
    content.push(renderUntil(position), <mark key={position} className={hit === current ? 'current' : ''}>{renderUntil(position + length)}</mark>);
  });
  content.push(renderUntil(text.length));
  return <>{content}</>;
});
