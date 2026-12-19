import { useEffect, useState } from 'react';
import { Dropdown } from '../components/Dropdown';
import { RefreshAction } from '../components/page-actions';
import { LoadError } from '../components/ui';
import { taskRanges, taskSummary, taskWindow } from '../lib/activity';
import type { TaskCard } from '../lib/fixtures';
import { store, useApp } from '../lib/store';

export function UsagePanel() {
  const app = useApp();
  const [range, setRange] = useState('7');
  const [price, setPrice] = useState('');
  const load = app.loads.tasks;
  useEffect(() => {
    if (app.live && !store.getSnapshot().loads.tasks.loading) store.refresh('tasks');
  }, [app.live, app.agentId]);
  const tasks = taskWindow(app.tasks, range);
  const summary = taskSummary(tasks);
  const models = new Map<string, TaskCard[]>();
  for (const task of tasks) {
    const model = [task.collaboration?.provider, task.collaboration?.model].filter(Boolean).join(' / ') || '未报告模型';
    if (!models.has(model)) models.set(model, []);
    models.get(model)!.push(task);
  }
  const estimate = price && summary.tokens !== undefined && Number(price) >= 0 ? summary.tokens * Number(price) / 1e6 : NaN;
  return <div className="panel" id="set-usage">
    <div className="panel-head"><b>使用统计 · {app.agentId}</b>
      <Dropdown label="统计周期" items={taskRanges} value={range} choose={setRange}/>
      <RefreshAction loading={load.loading} refresh={() => store.refresh('tasks')}/>
    </div>
    <div className="panel-body">
      <p className="hint">仅统计当前智能体已加载、在所选期间创建的任务。未上报的对话和后台调用不计入，不代表完整账单。</p>
      {load.error && <LoadError message={load.error} retrying={load.loading} onRetry={() => store.refresh('tasks')}/>}
      {!app.live ? <p>连接网关后可查看任务用量。</p> : !tasks.length ? <p>{load.loading ? '正在读取任务…' : '该时间段没有已加载的任务。'}</p> : <>
        <div className="shortcut-row"><span>Token · {summary.tokenReports}/{tasks.length} 个任务已上报</span><b>{summary.tokens?.toLocaleString() ?? '暂无数据'}</b></div>
        <div className="shortcut-row"><span>工具调用 · {summary.toolReports}/{tasks.length} 个任务已上报</span><b>{summary.tools?.toLocaleString() ?? '暂无数据'}</b></div>
        {[...models].map(([model, rows]) => {
          const totals = taskSummary(rows);
          return <details key={model}><summary className="shortcut-row">{model} · {rows.length} 个任务 · {totals.tokens?.toLocaleString() ?? '—'} Token</summary>
            {rows.map(task => <div key={task.id} className="shortcut-row"><span>{store.taskSource(task)} · {task.title}</span><b>{task.totalTokens ?? '—'} Token · {task.totalTools ?? '—'} 次调用</b></div>)}
          </details>;
        })}
        <div className="field"><label htmlFor="usage-rate">费用试算 · 每百万 Token 的综合单价（美元）</label>
          <input id="usage-rate" className="input" type="number" min="0" step="any" value={price} placeholder="按供应商账单填写平均单价" onChange={event => setPrice(event.target.value)}/>
          <p className="hint">{summary.tokens === undefined ? '暂无 Token 数据' : !price ? '未提供单价' : Number.isFinite(estimate) ? `已上报用量约 $${estimate.toFixed(4)}` : '请输入有效的非负单价'} · 仅供试算，不区分输入、输出与缓存价格。</p>
        </div>
      </>}
    </div>
  </div>;
}
