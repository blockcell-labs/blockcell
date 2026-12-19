import { useState } from 'react';
import { Icon } from '../components/icons';
import { library } from '../lib/knowledge';
import { store } from '../lib/store';
import { leaf, parent } from './knowledge-dialog';

export type Removed = {id:string; path:string; folder:boolean; deletedAt:number};
type Batch = {succeeded:string[]; failed:{id:string; error:string}[]};

function deletedTime(timestamp:number) {
  const minutes = Math.floor((Date.now() - timestamp)/60000);
  if (minutes < 1) return '刚刚';
  if (minutes < 60) return `${minutes} 分钟前`;
  if (minutes < 1440) return `${Math.floor(minutes/60)} 小时前`;
  return new Date(timestamp).toLocaleDateString('zh-CN');
}

export function KnowledgeBin({agent, entries, loading, error, refresh}: {
  agent:string; entries:Removed[]; loading:boolean; error:string; refresh:()=>void;
}) {
  const [checked, select] = useState(new Set<string>());
  const [errors, show] = useState(new Map<string,string>());
  const [busy, setBusy] = useState(false);
  const selected = entries.filter(row => checked.has(row.id));
  const all = entries.length > 0 && selected.length === entries.length;
  const disabled = busy || loading || !!error;

  async function run(action:'restore' | 'purge', rows:Removed[], clear = false) {
    if (disabled || !rows.length) return;
    const ids = rows.map(row => row.id);
    const label = action === 'restore' ? '恢复' : '永久删除';
    setBusy(true);
    try {
      if (action === 'purge') {
        const subject = rows.length === 1 ? `「${rows[0].path}」` : `选中的 ${rows.length} 项`;
        const confirmed = await store.confirmDialog({title:clear ? '清空回收站？' : '永久删除所选内容？',
          body:`将永久删除${clear ? `回收站中的 ${rows.length} 项` : subject}。${rows.some(row => row.folder) ? '所选文件夹下的全部内容也会删除。' : ''}此操作无法撤销。`,
          confirmLabel:'永久删除',danger:true});
        if (!confirmed || store.getSnapshot().agentId !== agent) return;
      }
      const result = await library<Batch>(agent,action,{ids});
      if (store.getSnapshot().agentId !== agent) return;
      const failed = new Map(result.failed.map(item => [item.id,item.error]));
      show(failed);
      select(previous => {
        const next = new Set(previous);
        for (const id of result.succeeded) next.delete(id);
        for (const id of failed.keys()) next.add(id);
        return next;
      });
      store.toast(`已${label} ${result.succeeded.length} 项${failed.size ? `，${failed.size} 项失败` : ''}`);
      refresh();
    } catch (reason) {
      store.toast(`${label}未完成：${reason instanceof Error ? reason.message : String(reason)}`);
      refresh();
    } finally { setBusy(false); }
  }

  return <section className="kb-document kb-bin" aria-label="回收站管理">
    <header><strong>回收站 · {entries.length}</strong>
      <button className="btn kb-danger" disabled={disabled || !entries.length} onClick={() => run('purge',entries,true)}>清空回收站</button>
    </header>
    {error ? <div role="alert">{error} <button className="btn" onClick={refresh}>重新加载</button></div> :
      !entries.length ? <div className="kb-bin-empty"><Icon name="i-trash" />{loading ? '正在读取回收站…' : '回收站为空'}</div> : <>
        <div className="kb-bin-list">
          <div className="kb-bin-row kb-bin-heading">
            <label><input type="checkbox" checked={all} disabled={disabled} ref={node => {if (node) node.indeterminate = !all && selected.length > 0;}}
              onChange={() => select(new Set(all ? [] : entries.map(row => row.id)))} />全选</label>
            <span>原位置</span><span>删除时间</span><span>操作</span>
          </div>
          {entries.map(row => <div key={row.id} className="kb-bin-row" data-checked={checked.has(row.id)}>
            <label title={row.path}><input type="checkbox" aria-label={`选择 ${row.path}`} checked={checked.has(row.id)} disabled={disabled}
              onChange={() => {
                const next = new Set(checked);
                if (next.has(row.id)) next.delete(row.id); else next.add(row.id);
                select(next);
              }} /><Icon name={row.folder ? 'i-folder' : 'i-doc'} /><span>{leaf(row.path)}</span></label>
            <span title={parent(row.path) || '根目录'}>{parent(row.path) || '根目录'}</span>
            <time title={new Date(row.deletedAt).toLocaleString('zh-CN')}>{deletedTime(row.deletedAt)}</time>
            <div className="kb-bin-actions">
              <button className="icon-btn" disabled={disabled} aria-label={`恢复 ${row.path}`} data-tip="恢复" onClick={() => run('restore',[row])}><Icon name="i-undo" /></button>
              <button className="icon-btn kb-danger" disabled={disabled} aria-label={`永久删除 ${row.path}`} data-tip="永久删除" onClick={() => run('purge',[row])}><Icon name="i-trash" /></button>
            </div>
            {errors.has(row.id) && <small role="alert">{errors.get(row.id)}</small>}
          </div>)}
        </div>
        {selected.length > 0 && <footer><span>已选择 {selected.length} 项</span>
          <button className="btn" disabled={disabled} onClick={() => run('restore',selected)}>批量恢复</button>
          <button className="btn kb-danger" disabled={disabled} onClick={() => run('purge',selected)}>永久删除</button>
        </footer>}
      </>}
  </section>;
}
