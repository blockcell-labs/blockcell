import { useMemo, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import SourceText from './SourceText';
import { usePreviewSelection } from '../../components/preview-selection';

export default function Code({ text, name, json, toolbar }: { text: string; name: string; json?: boolean; toolbar: HTMLDivElement | null }) {
  const [query, search] = useState('');
  const [wrap, toggle] = useState(/\.(txt|log|md|markdown|rst)$/i.test(name));
  const [hit, select] = useState(0);
  const pre = useRef<HTMLPreElement>(null);
  const body = useMemo(() => {
    if (json && text.length <= 512000) try { return JSON.stringify(JSON.parse(text), null, 2); } catch { return text; }
    return text;
  }, [text, json]);
  const numbers = useMemo(() => {
    if (wrap) return '';
    const count = body.split('\n', 10001).length;
    return count > 10000 ? '' : Array.from({ length: count }, (_, index) => index + 1).join('\n');
  }, [body, wrap]);
  const selection = usePreviewSelection();
  const hits = useMemo(() => {
    const positions: number[] = [];
    if (query) for (let start = body.indexOf(query); start >= 0 && positions.length < 500; start = body.indexOf(query, start + query.length)) positions.push(start);
    return positions;
  }, [body, query]);
  function next() {
    const index = (hit + 1) % hits.length;
    select(index); pre.current?.querySelectorAll('mark')[index]?.scrollIntoView({ block: 'center' });
  }
  const tools = <><input type="search" aria-label="查找文本" placeholder="查找文本" value={query} onChange={event => { search(event.target.value); select(0); }}
    onKeyDown={event => { if (event.key === 'Enter' && hits.length) next(); }} />
    {query && <button className="code-hits" data-tip="下一个匹配 · Enter" disabled={!hits.length} onClick={next}>{hits.length ? `${hit + 1}/${hits.length}` : '无匹配'}</button>}
    <button className="code-wrap" aria-label="自动换行" data-tip="自动换行" aria-pressed={wrap} onClick={() => toggle(!wrap)}>{toolbar ?
      <svg className="ico" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true"><path d="M3 5h18M3 11h14a4 4 0 0 1 0 8h-4m3-3-3 3 3 3M3 18h5" /></svg> : '自动换行'}</button></>;
  return <>{toolbar ? createPortal(tools, toolbar) : <div className="pv-tools">{tools}</div>}
    {selection.popup}<div className="output-content code-preview" onContextMenu={selection.onContextMenu}>
      {numbers && <pre className="line-numbers" aria-hidden="true">{numbers}</pre>}
      <pre ref={pre} className="file-pre" style={{ whiteSpace: wrap ? 'pre-wrap' : 'pre' }}>
        <SourceText name={name} text={body} hits={hits} length={query.length} current={hit} />
      </pre>
    </div></>;
}
