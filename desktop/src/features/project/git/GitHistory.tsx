import { useEffect, useState } from 'react';
import { store } from '../../../lib/store';
import { Icon } from '../../../components/icons';
import { Dropdown } from '../../../components/Dropdown';
import type { Commit, Compare, Git } from './controller';

export function GitHistory({ git, compare }: { git: Git; compare: Compare }) {
  const { project, data } = git;
  const [scope, choose] = useState('');
  const [base, select] = useState('');
  const [query, search] = useState('');
  const [author, filter] = useState('');
  const [offset, page] = useState(0);
  const [rows, set] = useState<Commit[]>([]);
  const [more, next] = useState(false);
  const [loading, wait] = useState(true);
  const [error, fail] = useState('');
  const [outgoing, mark] = useState(new Set<string>());
  const tip = git.remote?.tip;
  const head = data?.head;
  const pending = scope === ':pending';
  const ready = !!data;
  useEffect(() => {
    page(0); set([]); next(false); mark(new Set());
    if (pending && !tip) choose('');
  }, [scope, head, tip, pending]);
  useEffect(() => {
    if (!ready || (pending && !tip)) return;
    let active = true;
    wait(true); fail('');
    const range = `pending:${tip}`;
    if (!pending && tip && git.remote?.ahead && offset < git.remote.ahead) {
      project.call<Commit[]>('git_history', range, { slot: offset }).then(result => {
        if (active) mark(previous => new Set([...previous, ...result.map(row => row.id)]));
      }).catch(() => undefined);
    }
    project.call<Commit[]>('git_history', pending ? range : scope, { slot: offset }).then(result => {
      if (!active) return;
      set(previous => offset ? [...previous, ...result] : result);
      next(result.length === 30);
    }).catch(reason => { if (active) fail(String(reason)); }).finally(() => { if (active) wait(false); });
    return () => { active = false; };
  }, [project, scope, ready, head, tip, offset, pending, git.remote?.ahead]);
  const visible = rows.filter(row => `${row.title} ${row.id}`.toLowerCase().includes(query.toLowerCase().trim()) && row.author.toLowerCase().includes(author.toLowerCase().trim()));
  return <>
    <div className="git-history-tools">
      <div className="git-row"><Dropdown label="历史分支" searchable placeholder="当前分支" value={scope} choose={choose} items={[
        { value: '', label: '当前分支' }, ...(tip ? [{ value: ':pending', label: `待推送 · ${git.remote?.ahead ?? 0}` }] : []), { value: '*', label: '全部分支' }, ...(data?.branches ?? []).map(name => ({ value: name, label: name })),
      ]} /><button onClick={() => compare('git_graph', '', '提交图 · 最近 60 条')}>提交图</button></div>
      <input type="search" placeholder="搜索已加载的说明 / Hash" aria-label="搜索已加载的提交" value={query} onChange={event => search(event.target.value)} />
      <input type="search" placeholder="筛选作者" aria-label="筛选作者" value={author} onChange={event => filter(event.target.value)} />
      {base && <button onClick={() => select('')}>比较基准 {base.slice(0, 7)} ×</button>}
    </div>
    <div className="git-scroll git-history">
      {visible.map((row, index) => <div key={row.id}>
        {row.date !== visible[index - 1]?.date && <h4>{row.date}</h4>}
        <div className="git-row git-refs">{row.id === head && <b>{git.branch || 'HEAD'}</b>}{row.id === tip && <b>{git.target}</b>}{(pending || outgoing.has(row.id)) && <b>↑ 待推送</b>}</div>
        <button className="project-record" title={row.title} disabled={base === row.id} onClick={() => compare('revision_diff', row.id, `${base ? `${base.slice(0, 7)} → ` : ''}${row.id.slice(0, 7)} · ${row.title}`, base || undefined)}>
          {row.title}<small>{row.author} · {row.id.slice(0, 7)}</small>
        </button>
        <div className="git-row"><button title="复制完整 Hash" aria-label="复制完整 Hash" onClick={async () => {
          try { await navigator.clipboard.writeText(row.id); store.toast('已复制提交 Hash'); } catch { store.toast('复制失败'); }
        }}><Icon name="i-copy" /></button>
          <button onClick={() => select(base === row.id ? '' : row.id)}>{base === row.id ? '取消基准' : '设为比较基准'}</button>
        </div>
      </div>)}
      {error ? <p role="alert">{error}</p> : loading ? <p>正在读取历史…</p> : !visible.length && <p>{rows.length ? '已加载记录中无匹配项' : '暂无提交'}</p>}
      {more && !loading && <button onClick={() => page(rows.length)}>加载更多 · 已加载 {rows.length} 条</button>}
    </div>
  </>;
}
