import { useMemo, useRef, useState, type ReactNode } from 'react';
import Prism from 'prismjs';
import { usePreviewSelection } from '../../components/preview-selection';
import 'prismjs/components/prism-typescript';
import 'prismjs/components/prism-python';
import 'prismjs/components/prism-rust';
import 'prismjs/components/prism-json';
import 'prismjs/components/prism-bash';

const languages: Record<string, string> = { js: 'javascript', mjs: 'javascript', ts: 'typescript', py: 'python', rs: 'rust', sh: 'bash', html: 'markup', xml: 'markup' };
function tokens(value: Prism.TokenStream): ReactNode {
  if (typeof value === 'string') return value;
  if (Array.isArray(value)) return value.map((part, index) => <span key={index}>{tokens(part)}</span>);
  return <span className={`token ${value.type}`}>{tokens(value.content)}</span>;
}

export default function Code({ text, name, json }: { text: string; name: string; json?: boolean }) {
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
  const highlighted = useMemo(() => {
    const ext = name.split('.').pop()!.toLowerCase();
    const grammar = Prism.languages[languages[ext] ?? ext];
    if (!grammar || body.length > 48000 || typeof grammar !== 'object') return body;
    try { return tokens(Prism.tokenize(body, grammar)); } catch { return body; }
  }, [body, name]);
  const hits = useMemo(() => {
    const positions: number[] = [];
    if (query) for (let start = body.indexOf(query); start >= 0 && positions.length < 500; start = body.indexOf(query, start + query.length)) positions.push(start);
    return positions;
  }, [body, query]);
  function next() {
    const index = (hit + 1) % hits.length;
    select(index); pre.current?.querySelectorAll('mark')[index]?.scrollIntoView({ block: 'center' });
  }
  return <><div className="pv-tools"><input type="search" placeholder="查找文本" value={query} onChange={event => { search(event.target.value); select(0); }}
    onKeyDown={event => { if (event.key === 'Enter' && hits.length) next(); }} />
    {query && <button disabled={!hits.length} onClick={next}>{hits.length ? `${hit + 1} / ${hits.length}` : '无匹配'}</button>}
    <button aria-pressed={wrap} onClick={() => toggle(!wrap)}>自动换行</button></div>
    {selection.popup}<div className="output-content code-preview" onContextMenu={selection.onContextMenu}>{numbers && <pre className="line-numbers" aria-hidden="true">{numbers}</pre>}<pre ref={pre} className="file-pre" style={{ whiteSpace: wrap ? 'pre-wrap' : 'pre' }}>{hits.length ? <>
      {hits.map((position, index) => <span key={position}>{body.slice(index ? hits[index - 1] + query.length : 0, position)}<mark className={index === hit ? 'current' : ''}>{query}</mark></span>)}
      {body.slice(hits[hits.length - 1] + query.length)}</> : highlighted}</pre></div></>;
}
