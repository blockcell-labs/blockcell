import { useEffect, useRef, useState } from 'react';
import { store } from '../../lib/store';
import type { Project } from './model';
import type { SearchFilters } from './search';

interface Match { path: string; line: number; snippet: string; next: string; count: number }
interface Plan { token: string; items: Match[] }

export function Replace({ project, query, mode, filters }: { project: Project; query: string; mode: string; filters: SearchFilters }) {
  const [value, edit] = useState('');
  const [plan, show] = useState<Plan>();
  const [pending, wait] = useState(false);
  const [selected, select] = useState<string[]>([]);
  const [error, fail] = useState('');
  const request = useRef(0);
  useEffect(() => {
    show(undefined); fail(''); wait(false);
    return () => { request.current++; };
  }, [query, mode, value, filters, project.treeVersion]);
  const files = [...new Set(plan?.items.map(item => item.path))];
  const count = plan?.items.reduce((sum, item) => sum + (selected.includes(item.path) ? item.count : 0), 0);
  async function preview() {
    const token = ++request.current;
    wait(true); fail(''); show(undefined);
    try {
      const result = await project.call<Plan>('search', query, { base: mode, text: value, filters });
      if (token !== request.current) return;
      show(result); select([...new Set(result.items.map(item => item.path))]);
    } catch (reason) { if (token === request.current) fail(String(reason)); }
    finally { if (token === request.current) wait(false); }
  }
  async function apply() {
    if (!plan || !selected.length) return;
    const token = request.current;
    if (project.dirty) return store.toast('请先保存或关闭编辑器草稿');
    if (!await store.confirmDialog({ title: '写入选中的项目文件？', danger: true, confirmLabel: '确认替换',
      body: `将在 ${selected.length} 个文件中${value ? '替换' : '删除'} ${count} 处匹配，直接写入磁盘，不修改 Git 暂存区。请先确认预览或备份。` })) return;
    if (token !== request.current || project.busy || project.running || project.dirty || store.output.project !== project) return;
    project.busy = true; project.update();
    try {
      const completed = await project.call<number>('apply_replace', plan.token, { text: JSON.stringify(selected) });
      store.toast(`已替换 ${completed} 个文件`);
    } catch (reason) { fail(String(reason)); }
    finally { show(undefined); project.busy = false; void project.synchronize(); }
  }
  return <section className="project-replace">
    <input aria-label="替换文本" placeholder="替换为（留空删除）" value={value} onChange={event => edit(event.target.value)} />
    <small>逐行匹配，替换文本按原样写入，不展开 $1。</small>
    <button disabled={!query || pending || project.busy || project.running} onClick={preview}>{pending ? '生成预览…' : '预览替换'}</button>
    {error && <p role="alert">{error}</p>}
    {plan && (!files.length ? <p>没有需要替换的内容</p> : <>
      <button onClick={() => select(selected.length === files.length ? [] : files)}>{selected.length === files.length ? '取消全选' : '全选'}</button>
      {files.map(path => <div key={path}>
        <label><input type="checkbox" checked={selected.includes(path)} onChange={event => select(event.target.checked ? [...selected, path] : selected.filter(item => item !== path))} />{path}</label>
        {plan.items.filter(item => item.path === path).map(item => <pre key={item.line}>{item.line} 行<del>− {item.snippet}</del><ins>+ {item.next}</ins></pre>)}
      </div>)}
      <button disabled={!selected.length || project.busy || project.running} onClick={apply}>替换 {selected.length} 个文件 · {count} 处</button>
    </>)}
  </section>;
}
