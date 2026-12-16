import { useMemo, useReducer, useRef, useState } from 'react';
import type { Project } from './model';
import { useSearchPanel, type Hit, type SearchKind } from './search';
import { Replace } from './Replace';
import { Icon } from '../../components/icons';

const modes = [
  ['names', '文件名', '⌘P', '搜索文件路径'],
  ['content', '内容', '⌘⇧F', '搜索项目内容'],
  ['symbols', '符号', '⌘T', '搜索函数、类或类型'],
] as const;

function Snippet({ hit }: { hit: Hit }) {
  const { snippet = '', offset = 0, length = 0 } = hit;
  return <>{snippet.slice(0, offset)}<mark>{snippet.slice(offset, offset + length)}</mark>{snippet.slice(offset + length)}</>;
}

export function Search({ project, open }: { project: Project; open: (hit: Hit) => void }) {
  const state = project.search;
  const { kind, terms, regex, sensitive, whole, directory, include, exclude, collapsed } = state;
  const content = kind === 'content';
  const term = content ? terms[kind] : terms[kind].trim();
  const mode = content ? `${regex ? 'regex' : 'literal'}${sensitive ? '-case' : ''}` : kind;
  const filters = useMemo(() => ({ directory, include, exclude, whole: content && whole }), [directory, include, exclude, content, whole]);
  const results = useSearchPanel(project, term, mode, filters);
  const input = useRef<HTMLInputElement>(null);
  const [replace, toggle] = useState(false);
  const [selected, highlight] = useState(0);
  const [, refresh] = useReducer(value => value + 1, 0);
  function change() { collapsed.clear(); highlight(0); refresh(); }
  function select(kind: SearchKind) {
    state.kind = kind; highlight(0); refresh(); input.current?.focus(); input.current?.select();
  }
  const groups = new Map<string, Hit[]>();
  const items = results?.items ?? [];
  if (content) for (const hit of items) {
    if (!groups.has(hit.path)) groups.set(hit.path, []);
    groups.get(hit.path)!.push(hit);
  }
  const visible = content ? items.filter(hit => !collapsed.has(hit.path)) : items;
  const current = visible[selected] ?? visible[0];
  const scoped = !!(directory || include || exclude);
  function row(hit: Hit) {
    return <button className="project-hit" key={JSON.stringify([hit.path, hit.line, hit.column])} title={hit.path}
      aria-current={hit === current} onClick={() => { highlight(visible.indexOf(hit)); open(hit); }}>
      {content ? <><small>{hit.line}</small><code><Snippet hit={hit} /></code></> : <>
        <span>{hit.symbol ?? hit.path.split('/').pop()}{hit.folder && '/'}</span>
        {(hit.symbol || hit.path.includes('/')) && <small>{hit.symbol ? `${hit.path}:${hit.line}` : hit.path.slice(0, hit.path.lastIndexOf('/'))}</small>}
      </>}
    </button>;
  }
  return <section className="project-search">
    <div className="project-tools">{modes.map(([id, label, key]) => <button key={id} data-tip={`${label} ${key}`} aria-pressed={kind === id} onClick={() => select(id)}>{label}</button>)}</div>
    <input ref={input} autoFocus type="search" placeholder={modes.find(item => item[0] === kind)![3]} value={terms[kind]}
      onChange={event => { terms[kind] = event.target.value; change(); }} onKeyDown={event => {
        if (event.nativeEvent.isComposing) return;
        if (event.key === 'Escape') {
          event.currentTarget.closest('.project-panel')?.querySelector<HTMLElement>('.project-editor .cm-content')?.focus();
          return;
        }
        if (!current) return;
        if (event.key === 'Enter') { event.preventDefault(); open(current); }
        if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
          event.preventDefault();
          const next = (visible.indexOf(current) + (event.key === 'ArrowDown' ? 1 : -1) + visible.length) % visible.length;
          highlight(next);
          event.currentTarget.parentElement?.querySelectorAll('.project-hit')[next]?.scrollIntoView({ block: 'nearest' });
        }
      }} />
    <div className="project-tools">
      {content && <>
        {([['sensitive', '区分大小写', 'Aa'], ['whole', '全词匹配', 'ab'], ['regex', '正则', '.*']] as const).map(([field, label, text]) =>
          <button key={field} aria-label={label} data-tip={label} aria-pressed={state[field]} onClick={() => { state[field] = !state[field]; change(); }}>{text}</button>)}
        {project.info.trusted && <button aria-pressed={replace} onClick={() => toggle(!replace)}>替换</button>}
      </>}
      <button aria-label="筛选条件" aria-expanded={state.filtersOpen} aria-pressed={scoped || state.filtersOpen} onClick={() => { state.filtersOpen = !state.filtersOpen; refresh(); }}>筛选{scoped && '·'}</button>
    </div>
    {state.filtersOpen && <div className="search-filters">
      {([['directory', '项目相对目录', '目录：src'], ['include', '包含文件', '包含：*.ts, *.tsx'], ['exclude', '排除文件', '排除：*.test.ts, docs/**']] as const).map(([field, label, placeholder]) =>
        <input key={field} aria-label={label} placeholder={placeholder} value={state[field]} onChange={event => { state[field] = event.target.value; change(); }} />)}
      {scoped && <button onClick={() => { state.directory = state.include = state.exclude = ''; change(); }}>清除筛选</button>}
    </div>}
    {content && replace && project.info.trusted && <Replace project={project} query={term} mode={mode} filters={filters} />}
    {!term && kind !== 'symbols' ? <p>{content ? '搜索磁盘文本，单文件不超过 1 MiB。' : '输入文件名或路径，支持模糊匹配。'}</p>
      : !results ? <p>搜索中…</p> : <>
        {!items.length ? <p>{results.error || '没有匹配项'}</p> : content ? <>
          <div className="search-summary">{groups.size} 个文件 · {items.length} 处匹配{results.pending && ' · 搜索中…'}</div>
          {[...groups].map(([path, hits]) => <div key={path}>
            <button className="search-group" title={path} aria-expanded={!collapsed.has(path)} onClick={() => {
              if (collapsed.has(path)) collapsed.delete(path); else collapsed.add(path);
              highlight(0); refresh();
            }}><Icon name={collapsed.has(path) ? 'i-chev-r' : 'i-chev-d'} /><span dir="auto">{path}</span><small>{hits.length}</small></button>
            {!collapsed.has(path) && hits.map(row)}
          </div>)}
        </> : items.map(row)}
        {results.limited && <p>仅显示部分结果，请缩小搜索范围。</p>}
      </>}
  </section>;
}
