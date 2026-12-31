import { useLayoutEffect, useMemo, useRef, useState } from 'react';
import { duration, elapsed, livePhase, timingSummary, type TraceItem, type TraceTurn } from '../lib/trajectory';
import type { CodeLocation } from '../lib/types';
import { RunElapsed } from '../components/run-elapsed';
import { Icon } from '../components/icons';
import { TraceDetail } from './trace-detail';
import { useTrace, type TraceData, type TraceSource } from './trace-data';
import './trajectory.css';

type Locate = (location:CodeLocation)=>void;
type TraceJump = {id:string};
const decisions: Record<string,string> = {approved:'已允许',denied:'已拒绝',closed:'已关闭',timeout:'超时'};
const outcomes: Record<string,string> = {failed:'执行失败',rejected:'未执行',timed_out:'执行超时',cancelled:'已取消',unknown:'结果未知',not_started:'未开始'};
const legend = [['request','请求'],['tool','工具'],['approval','授权'],['compaction','压缩'],['other','其他']] as const;

function title(entry:TraceItem) {
  const start = entry.start.payload, end = entry.end?.payload;
  switch (entry.type) {
    case 'request': return `请求 #${entry.start.step ?? '—'}${entry.bad ? ' · 失败' : ''}`;
    case 'approval': return `${start.scope === 'path' ? '路径' : start.scope === 'skill' ? '技能' : '操作'}授权 · ${decisions[end?.decision ?? ''] ?? '等待确认'}`;
    case 'tool': return [start.tool,start.label,end?.code === 'PATH_CONFIRMATION_TIMEOUT' ? '授权超时' : outcomes[end?.outcome ?? ''] ?? (entry.bad ? '异常' : '')].filter(Boolean).join(' · ');
    case 'skill': return `加载技能 · ${start.name ?? '—'}`;
    case 'child': return `子 Agent ${start.label ?? ''} · ${end ? end.success ? '已返回' : '异常结束' : '待返回'}`;
    case 'compaction': return `上下文压缩${end?.tokens_after != null ? ` · ${end.tokens_before ?? '—'} → ${end.tokens_after}` : ''}`;
    case 'gap': return '执行前等待 · 原因未记录';
    case 'reply': return '最终回复';
  }
}

function Member({source,entry,running,locate}: {source:TraceSource; entry:TraceItem; running:boolean; locate?:Locate}) {
  const data = useTrace({...source,child:entry.start.seq},running && !entry.end);
  if (data.failed) return <button className="local-link" onClick={() => data.refresh.current()}>子任务轨迹不可用，重试</button>;
  if (!data.turns.length) return <p>{data.loading ? '读取子任务…' : '未记录独立轨迹'}</p>;
  return <section className="trace-member">
    <p>该成员的独立会话 · 返回不代表验收通过</p>
    {data.more && <button className="local-link" onClick={() => data.refresh.current(true)}>更早的子任务记录</button>}
    {data.turns.map(turn => <Turn key={turn.id} turn={turn} data={data} latest={turn === data.turns.at(-1)} locate={locate} filter="" errors={false} />)}
  </section>;
}

function Row({entry,source,running,locate}: {entry:TraceItem; source:TraceSource; running:boolean; locate?:Locate}) {
  const [open,toggle] = useState(false);
  const label = title(entry);
  const state = entry.bad ? 'error' : entry.type === 'gap' ? 'gap' : entry.end ? 'done' : running ? 'live' : 'unknown';
  const attempts = entry.activity.filter(event => event.payload.phase === 'attempt_end');
  const retried = attempts.length > 1 || entry.activity.some(event => event.payload.phase === 'retry');
  return <div className="trace-row" data-status={state} data-kind={entry.type}>
    <button className="trace-event" aria-expanded={open} onClick={() => toggle(!open)} title={label}>
      <i aria-hidden="true">{({error:'!',gap:'◷',done:'✓',live:'●',unknown:'?'})[state]}</i>
      <span>{label}</span>
      {retried && <small>{entry.end && !entry.bad ? '重试恢复' : '重试'}</small>}
      <time>{state === 'live' ? '进行中' : state === 'unknown' ? '未确认' : entry.ms == null ? '' : elapsed(entry.ms)}</time>
      <Icon name="i-chev-d" />
    </button>
    {open && <>
      <TraceDetail source={source} entry={entry} locate={locate} />
      {entry.type === 'child' && !source.child && entry.start.kind === 'subagent/spawn' && entry.start.payload.task_id?.startsWith('team-') &&
        <Member source={source} entry={entry} running={running} locate={locate} />}
    </>}
  </div>;
}

function matches(entry:TraceItem, filter:string, errors:boolean) {
  if (errors && !entry.bad && !entry.activity.some(event => event.payload.failure)) return false;
  return !filter || [title(entry),entry.end?.payload.model,entry.end?.payload.provider,entry.end?.payload.code,entry.start.payload.task_id,
    ...entry.activity.map(event => event.payload.failure)].join(' ').toLowerCase().includes(filter);
}

function Turn({turn,data,latest,filter,errors,locate,target}: {turn:TraceTurn; data:TraceData; latest:boolean; filter:string;
  errors:boolean; locate?:Locate; target?:TraceJump}) {
  const [expanded,toggle] = useState<boolean>();
  const ref = useRef<HTMLElement>(null);
  const running = latest && data.running && !turn.end;
  const open = !!filter || errors || (expanded ?? latest);
  const total = duration(turn.start,turn.end);
  const timing = useMemo(() => open ? timingSummary(turn) : undefined, [open,turn]);
  const inTitle = filter && turn.label?.toLowerCase().includes(filter);
  const pass = (entry:TraceItem) => matches(entry,inTitle ? '' : filter,errors);
  const entries = filter || errors ? turn.items.filter(entry => pass(entry) || entry.children.some(pass)) : turn.items;
  const status = turn.end?.payload.has_error ? '运行中断' : turn.end ? '已结束' : running ? livePhase(turn) : '结束状态未记录';
  useLayoutEffect(() => {
    if (target) {
      toggle(true);
      const element = running ? ref.current?.querySelector('.trace-row[data-status="live"]') ?? ref.current : ref.current;
      element?.scrollIntoView({block:'nearest'});
    }
  },[target]);
  if (!target && (filter || errors) && !entries.length && !(turn.end?.payload.has_error && !filter)) return null;
  return <section className="trace-turn" ref={ref} data-turn-id={turn.id}>
    <button className="trace-head" aria-expanded={open} onClick={() => toggle(!open)} disabled={!!filter || errors}>
      <Icon name="i-chev-d" />
      <strong title={turn.label}>{turn.label || (turn.id === 'outside' ? '轮次外活动' : !turn.start ? '部分记录' : '本轮运行')}</strong>
      <time>{running && turn.start ? <RunElapsed since={turn.start.time} /> : elapsed(total)}</time>
    </button>
    {open && <>
      <div className="trace-stats">
        <b data-failed={!!turn.end?.payload.has_error}>{status}</b>{!turn.start && <span>仅已加载部分</span>}
        <span>{turn.requests} 次请求</span><span>{turn.tools} 次工具</span>
        {!!turn.retries && <span>{turn.retries} 次重试</span>}
        {!!turn.errors && <span className="trace-bad">{turn.errors} 项异常</span>}
        {!!turn.reported && <span title="当前已加载模型响应，不含子 Agent 和未上报的调用">{turn.reported < turn.requests && '已上报 '}{turn.total.toLocaleString('en-US')} Tokens</span>}
      </div>
      {!filter && !errors && total != null && total > 0 && timing && <><div className="trace-bar" aria-label="执行耗时分布">
        {turn.items.flatMap(entry => [entry,...entry.children]).filter(entry => ['request','tool','approval','compaction'].includes(entry.type) && entry.ms).map(entry =>
          <button key={entry.start.seq} data-kind={entry.type} title={`${title(entry)} · ${elapsed(entry.ms)}`} aria-label={`定位${title(entry)}`}
            style={{left:`${100*(entry.start.time-turn.start!.time)/total}%`,width:`${100*entry.ms!/total}%`}}
            onClick={() => ref.current?.querySelector<HTMLButtonElement>(`[data-seq="${entry.start.seq}"] .trace-event`)?.focus()} />)}
      </div>
      <div className="trace-legend" title="并行区间只统计一次。请求包含重试和退避；其他包含准备、调度及无法归因的时间。">
        {legend.map(([kind,name]) => timing[kind] > 0 && <span key={kind}><i data-kind={kind} />{name} {elapsed(timing[kind])}</span>)}
      </div></>}
      {turn.end?.payload.has_error && <TraceDetail source={data.source} entry={{type:'reply',start:turn.end,end:turn.end,children:[],activity:[],bad:true}} />}
      {entries.map(entry => <div key={entry.start.seq} data-seq={entry.start.seq} className="trace-group">
        <Row entry={entry} source={data.source} running={running} locate={locate} />
        {entry.children.filter(child => pass(child) || (!errors && pass(entry))).map(child =>
          <div className="trace-nested" key={child.start.seq} data-seq={child.start.seq}>
            <Row entry={child} source={data.source} running={running} locate={locate} />
          </div>)}
      </div>)}
    </>}
  </section>;
}

export function Trajectory({data,target,locate,visible}: {data:TraceData;target?:TraceJump;locate?:Locate;visible:boolean}) {
  const [text,search] = useState('');
  const [errors,showErrors] = useState(false);
  const [paused,pause] = useState(false);
  const root = useRef<HTMLDivElement>(null);
  const filter = text.trim().toLowerCase();
  useLayoutEffect(() => {
    const pane = root.current?.closest('.insp-run');
    if (!pane || !visible) return;
    const check = () => pause(pane.scrollHeight - pane.clientHeight - pane.scrollTop > 3);
    const wheel = (event:Event) => { if ((event as WheelEvent).deltaY < 0) pause(true); };
    pane.addEventListener('scroll',check);
    pane.addEventListener('wheel',wheel,{passive:true});
    return () => { pane.removeEventListener('scroll',check); pane.removeEventListener('wheel',wheel); };
  },[visible]);
  useLayoutEffect(() => {
    if (target) { search(''); showErrors(false); }
  },[target]);
  useLayoutEffect(() => {
    if (target) return;
    if (visible && !paused && !filter && !errors && data.running) {
      const pane = root.current?.closest('.insp-run');
      if (pane) pane.scrollTop = pane.scrollHeight;
    }
  },[visible,data.turns,data.running,paused,filter,errors,target]);
  return <div className="trace-panel" ref={root}>
    <div className="trace-controls">
      <strong>运行轨迹</strong>
      <input type="search" placeholder="搜索已加载记录" aria-label="搜索运行轨迹" value={text} onChange={event => search(event.target.value)} />
      <button title="只看异常与重试" aria-pressed={errors} onClick={() => showErrors(!errors)}>异常</button>
    </div>
    {data.more && <button className="trace-more" disabled={data.loading} onClick={() => {pause(true);data.refresh.current(true);}}>{data.loading ? '读取中…' : '加载更早的轨迹'}</button>}
    <div className="trace-turns">
      {data.turns.map(turn => <Turn key={turn.id} data={data} turn={turn} latest={turn === data.turns.at(-1)}
        target={target?.id === turn.id ? target : undefined} locate={locate} filter={filter} errors={errors} />)}
    </div>
    {paused && !filter && !errors && <button className="trace-follow" onClick={() => {
      const pane = root.current?.closest('.insp-run');
      if (pane) pane.scrollTop = pane.scrollHeight;
      pause(false);
    }}>↓ 回到最新</button>}
  </div>;
}
