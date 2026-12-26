import { useEffect, useMemo, useState } from 'react';
import { RefreshAction } from '../components/page-actions';
import { LoadError, Skeleton } from '../components/ui';
import { API } from '../lib/api';
import { useApp } from '../lib/store';
import { usagePeriods, usageSummary, type UsageReport } from '../lib/token-usage';
import './usage.css';

const ranges = [[1, '今天'], [7, '近 7 天'], [30, '近 30 天'], [0, '全部']] as const;
const sources: Record<string, string> = {
  chat: '普通对话', project: '项目对话', cron: '定时任务', subagent: '子智能体',
  background: '后台调用', embedding: '向量嵌入', plugin: '插件调用',
};
const colors = ['#db7546', '#54998e', '#8293bf', '#d8b67e', '#ad82b5', '#8ba961'];
const format = (value: number | null) => value === null ? '未上报' : value.toLocaleString('en-US');
const compact = new Intl.NumberFormat('en', { notation: 'compact' });
const label = (period: string) => period.length === 1 ? `${String(Number(period) * 3).padStart(2, '0')}:00` : period.slice(5).replace('-', '/');
const time = new Intl.DateTimeFormat('zh-CN', { month: '2-digit', day: '2-digit', hour: '2-digit', minute: '2-digit', hour12: false });

export function UsagePanel() {
  const { agentId, live, sessions } = useApp();
  const [days, setDays] = useState(7);
  const [model, setModel] = useState<string>();
  const [period, setPeriod] = useState<string>();
  const [recent, setRecent] = useState(false);
  const [offset, setOffset] = useState(0);
  const [version, setVersion] = useState(0);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState('');
  const [report, setReport] = useState<UsageReport>();
  const refresh = () => { setOffset(0); setVersion(value => value + 1); };
  const clear = () => { setModel(undefined); setPeriod(undefined); setOffset(0); };

  useEffect(() => {
    if (!live) { setReport(undefined); return; }
    const request = new AbortController();
    const query = new URLSearchParams({ days: String(days), recent: String(recent), offset: String(offset) });
    if (model !== undefined) query.set('model', model);
    if (period !== undefined) query.set('period', period);
    setLoading(true);
    setError('');
    API.tokenUsage(agentId, query, request.signal).then(result => {
      if (!request.signal.aborted) setReport(result);
    }).catch(reason => {
      if (!request.signal.aborted) setError(reason instanceof Error ? reason.message : '读取 Token 用量失败');
    }).finally(() => { if (!request.signal.aborted) setLoading(false); });
    return () => request.abort();
  }, [live, agentId, days, recent, offset, model, period, version]);

  const summary = useMemo(() => usageSummary(report?.buckets ?? []), [report]);
  const periods = useMemo(() => usagePeriods(days, report?.buckets ?? []), [days, report]);
  const peak = Math.max(4, ...Array.from(summary.periods.values(), item => item.total ?? 0));
  const scale = 10 ** Math.floor(Math.log10(peak));
  const step = Math.ceil(Math.ceil(peak / scale * 2.5) * scale / 10);
  const total = summary.total ?? 0;
  let end = 0;
  const models = summary.models.map((item, index) => {
    const color = colors[index % colors.length];
    const share = total ? (item.total ?? 0) * 100 / total : 0;
    const start = end;
    end += share;
    return { ...item, color, share, segment: `${color} ${start}% ${end}%` };
  });
  const dates = days === 1 ? '今天' : periods.length ? `${periods[0]} 至 ${periods[periods.length - 1]}` : '';
  return <div id="set-usage" className="usage-view">
    <div className="usage-line usage-title">
      <div><h2>Token 用量</h2><small>当前智能体 · {agentId}　{dates}</small></div>
      <div className="usage-line"><div className="seg" role="group" aria-label="统计周期">
        {ranges.map(([value, name]) => <button key={value} aria-pressed={days === value} className={days === value ? 'on' : ''}
          onClick={() => { if (days !== value) { setReport(undefined); setDays(value); clear(); } }}>{name}</button>)}
      </div>{live && <RefreshAction loading={loading} refresh={refresh}/>}</div>
    </div>
    {!live ? <p className="hint">连接本地服务后可查看 Token 用量。</p> : error ? <LoadError message={error} onRetry={refresh}/> : !report ? <Skeleton rows={3} height={72}/> : !summary.calls ?
      <div className="panel usage-empty">该时间段暂无模型调用记录。<small>仅统计启用此版本后记录的调用。</small></div> : <>
      <div className="usage-overview">
        <section className="panel"><div className="usage-line"><b>累计消耗</b><small>{days === 1 ? '每 3 小时' : days ? '每日消耗' : '有调用的日期'}</small></div>
          <div className="usage-total">{format(summary.total)} {summary.total !== null && <small>Token</small>}</div>
          <small>{summary.reported} / {summary.calls} 次调用已上报{summary.reported < summary.calls && ` · ${summary.calls - summary.reported} 次未计入`}</small>
          <div className="usage-parts">{['输入', '输出', '缓存读取', '缓存写入'].map((name, index) => summary.parts[index] !== null && <small key={name}>{name} {format(summary.parts[index])}</small>)}</div>
          <div className="usage-plot"><div className="usage-axis">{[4,3,2,1,0].map(mark => <span key={mark}>{compact.format(mark * step)}</span>)}</div>
            <div className="usage-scroll"><div className="usage-bars" style={{ minWidth: periods.length * 10 }}>
              {periods.map((key, index) => {
                const item = summary.periods.get(key);
                const hint = `${days === 1 ? label(key) : key} · ${!item ? '暂无调用' : item.total === null ? '未上报' : `${format(item.total)} Token`}`;
                const tick = periods.length <= 8 || index % Math.ceil(periods.length / 6) === 0;
                return <button key={key} aria-label={hint} title={hint} aria-pressed={period === key} disabled={!item}
                  onClick={() => { setPeriod(period === key ? undefined : key); setOffset(0); }}>
                  <i style={{ height: `${(item?.total ?? 0) / step * 25}%` }}/>{tick && <span>{label(key)}</span>}
                </button>;
              })}
            </div></div>
          </div>
        </section>
        <section className="panel"><b>模型分布</b>
          <div className="usage-ring" style={{ background: total ? `conic-gradient(${models.map(item => item.segment).join(',')})` : 'var(--line)' }}>
            <div><strong>{models.length}</strong><small>个模型</small></div>
          </div>
          <div className="usage-models">{models.map(item => <button key={item.name} title={`${item.name} · ${item.reported}/${item.calls} 次已上报`} aria-pressed={item.name === model}
            onClick={() => { setModel(item.name === model ? undefined : item.name); setOffset(0); }}>
            <i style={{background:item.color}}/><span>{item.name}</span><b>{format(item.total)}</b><small>{total && item.total !== null ? `${item.share.toFixed(1)}%` : '—'}</small>
          </button>)}</div>
        </section>
      </div>
      <section className="panel usage-details" aria-busy={loading}>
        <div className="usage-line"><b>任务明细</b>{(period !== undefined || model !== undefined) && <button className="usage-filter" onClick={clear}>{[period && label(period),model].filter(Boolean).join(' · ')} ×</button>}
          <div className="seg">{['消耗优先','时间优先'].map((text,index) => <button key={text} className={recent === !!index ? 'on' : ''} aria-pressed={recent === !!index}
            onClick={() => { setRecent(!!index); setOffset(0); }}>{text}</button>)}</div>
        </div>
        <table><thead><tr><th>任务名称</th><th>模型</th><th>最近调用</th><th>Token 消耗</th></tr></thead>
          <tbody>{report.rows.map(row => {
            const title = row.session && sessions.find(session => session.serverId === row.session || session.id === row.session)?.title;
            const source = sources[row.source] ?? '其他调用';
            return <tr key={JSON.stringify([row.turn,row.model,row.provider])}>
              <td title={title || source}>{title || source}<small>{title && `${source} · `}{row.calls} 次调用{row.reported !== row.calls && ` · ${row.calls-row.reported} 次未上报`}</small></td>
              <td title={`${row.provider} / ${row.model}`}>{row.model}</td><td>{time.format(row.at)}</td><td>{format(row.total)}</td>
            </tr>;
          })}</tbody>
        </table>
        {!report.rows.length && <div className="usage-empty">当前筛选下没有记录</div>}
        {(offset > 0 || report.more) && <div className="usage-pages"><button disabled={!offset || loading} onClick={() => setOffset(offset - 5)}>上一页</button>
          <small>第 {offset / 5 + 1} 页</small><button disabled={!report.more || loading} onClick={() => setOffset(offset + 5)}>下一页</button></div>}
      </section>
      <details className="hint"><summary>统计范围与说明</summary>按模型调用结束时间统计，明细按回合和模型归组。仅汇总已上报的字段，缓存属于输入，不重复累加。点击柱形和模型可筛选明细。历史任务不回填。</details>
    </>}
  </div>;
}
