import { useEffect, useState, type ReactNode } from 'react';
import { API } from '../lib/api';
import { decodeTool } from '../lib/tool-events';
import { IconButton, useCopy } from '../components/CopyButton';
import { contextChanges, editDiff, elapsed, requestUsage, type TraceItem, type TracePayload } from '../lib/trajectory';
import type { CodeLocation } from '../lib/types';
import type { TraceSource } from './trace-data';

const count = (value?: number | null) => value == null ? '—' : value.toLocaleString('en-US');
const percent = (value: number | null) => value === null ? '—' : `${value.toFixed(1)}%`;
const delta = (now?: number, prev?: number) => now == null || prev == null ? '' : ` (${now > prev ? '+' : ''}${count(now-prev)})`;

function Field({label,children}: {label:string; children:ReactNode}) {
  return <div className="ctx-row"><span>{label}</span><b>{children ?? '—'}</b></div>;
}

function TextBlock({label,value,diff}: {label:string;value:unknown;diff?:boolean}) {
  const {copy,copied} = useCopy();
  if (value == null || value === '') return null;
  const text = typeof value === 'string' ? value : JSON.stringify(value,null,2);
  return <div className="trace-text"><header>{label}<IconButton icon="i-copy" label={`复制${label}`} copied={copied} onClick={() => void copy(text)} /></header>
    <pre>{diff ? text.split('\n').map((line,index) => <span key={index} data-sign={line[0]}>{line}{'\n'}</span>) : text}</pre></div>;
}

function RequestDetail({entry}: {entry:TraceItem}) {
  const start = entry.start.payload;
  const end = entry.end?.payload;
  const usage = requestUsage(end?.usage);
  const before = entry.previous?.start.payload;
  const changes = before && contextChanges(start,before);
  const prevUsage = requestUsage(entry.previous?.end?.payload.usage);
  const attempts = entry.activity.filter(event => event.payload.phase === 'attempt_end');
  const first = entry.activity.find(event => event.payload.phase === 'first_delta');
  const waits = entry.activity.filter(event => event.payload.phase === 'retry');
  const parts = [['system','系统提示词'],['tools','工具定义'],['tool_results','工具结果'],['user','用户与注入上下文'],['assistant','助手与调用']] as const;
  return <>
    <Field label="模型">{end?.model ?? attempts.at(-1)?.payload.model}</Field>
    <Field label="Provider">{end?.provider ?? attempts.at(-1)?.payload.provider}</Field>
    <Field label="结束原因">{end?.finish_reason}</Field>
    <Field label="首段输出（含重试）">{elapsed(first && Math.max(0, first.time - entry.start.time))}</Field>
    <Field label="输入 / 输出">{count(usage.input)} / {count(usage.output)}</Field>
    <Field label="缓存读取 / 写入">{count(usage.read)} / {count(usage.write)}</Field>
    <Field label="未缓存输入">{count(usage.uncached)}</Field>
    <Field label="缓存命中">{percent(usage.hit)}</Field>
    <Field label="合计 Token">{count(usage.total)}</Field>
    <details><summary>上下文{before && ' · 对比上次请求'}</summary>
      <Field label="消息数">{count(start.message_count)}{delta(start.message_count,before?.message_count)}</Field>
      <Field label="工具数">{count(start.tool_count)}{delta(start.tool_count,before?.tool_count)}</Field>
      {changes && <>
        <Field label="系统提示词">{changes.system}</Field><Field label="工具定义">{changes.tools}</Field>
        <Field label="输入 Token">{count(usage.input)}{delta(usage.input ?? undefined,prevUsage.input ?? undefined)}</Field>
        {usage.hit !== null && prevUsage.hit !== null && <Field label="命中率变化">{(usage.hit-prevUsage.hit).toFixed(1)} 个百分点</Field>}
      </>}
      {start.context ? <>
        <p>分项为估算 Token，括号为增减量</p>
        {parts.map(([key,label]) => <Field label={label} key={key}>{count(start.context?.[key])}{delta(start.context?.[key],before?.context?.[key])}</Field>)}
        <Field label="配置窗口">{count(start.context.window)}</Field>
        <Field label="压缩阈值">{count(start.context.compact_at)}</Field>
      </> : <><Field label="系统提示词字节">{count(start.system_bytes)}</Field><Field label="工具定义字节">{count(start.tool_schema_bytes)}</Field></>}
    </details>
    {!!attempts.length && <details open={attempts.length > 1 || entry.bad}><summary>模型调用 · {attempts.length} 次尝试</summary>
      {attempts.map(({payload,seq},index) => <section key={seq}>
        <Field label={`#${index+1} ${payload.model ?? ''}`}>{elapsed(payload.duration_ms)}</Field>
        <Field label="首字节 / 首事件">{elapsed(payload.timing?.first_byte_ms)} / {elapsed(payload.timing?.first_output_ms)}</Field>
        {payload.timing?.http_status != null && <Field label="响应状态">{payload.timing.http_status}</Field>}
        {payload.failure && <Field label="失败原因">{payload.failure} {payload.timing?.timeout_phase}</Field>}
      </section>)}
      {waits.map(({seq,payload}) => <Field key={seq} label="计划重试等待">{elapsed(payload.delay_ms)}</Field>)}
    </details>}
  </>;
}

interface Props {entry:TraceItem; source:TraceSource; locate?: (location:CodeLocation)=>void}

function Content({entry,source,locate}: Props) {
  const {agent, query, child} = source;
  const start = entry.start.seq, end = entry.end?.seq;
  const [detail,set] = useState<TracePayload[] | null>();
  useEffect(() => {
    const request = new AbortController();
    const ids = end && end !== start ? [start,end] : [start];
    set(undefined);
    void Promise.all(ids.map(async seq => {
      const params = new URLSearchParams(query);
      params.set('detail',String(seq));
      if (child) params.set('child',String(child));
      const row = await API.trajectoryDetail(agent,params,request.signal);
      if (row.seq !== seq) throw new Error('事件已变化');
      return row.payload;
    })).then(values => { if (!request.signal.aborted) set(values); }).catch(() => { if (!request.signal.aborted) set(null); });
    return () => request.abort();
  },[agent,query,child,start,end]);
  if (!detail) return <p>{detail === null ? '详情不可用，请重新展开' : '读取详情…'}</p>;
  const input = detail[0], output = detail.at(-1)!;
  const args = input.arguments;
  const tool = input.tool;
  const diff = tool === 'apply_patch' || tool === 'edit_file' ? editDiff(args) : '';
  const decoded = tool && entry.end ? decodeTool(output as Record<string,unknown>) : null;
  const file = args?.path ?? args?.file_path;
  const locations = decoded?.locations ?? [];
  return <>
    {input.environment && <Field label="执行环境">{input.environment}</Field>}
    {decoded?.exitCode != null && <Field label="退出码">{decoded.exitCode}</Field>}
    {locate && typeof file === 'string' && !file.split('/').includes('..') && <button className="local-link" onClick={() => locate({path:file,line:1,message:''})}>在项目中查看文件</button>}
    {locate && locations.map(location => <button key={`${location.path}:${location.line}:${location.column}`} className="local-link" onClick={() => locate(location)}>{location.path}:{location.line}</button>)}
    {diff && <TextBlock label={entry.bad ? '未应用的变更请求' : '请求变更'} value={diff} diff />}
    <TextBlock label={tool === 'update_plan' ? '任务计划' : '调用参数'} value={args} />
    <TextBlock label="执行结果" value={output.result} />
    <TextBlock label="回复" value={output.content} />
    <TextBlock label="交付报告" value={output.summary} />
    <TextBlock label="错误" value={output.error} />
  </>;
}

export function TraceDetail(props: Props) {
  const {entry} = props;
  const data = entry.end?.payload ?? entry.start.payload;
  return <div className="trace-detail">
    <Field label="开始时间">{new Date(entry.start.time).toLocaleTimeString()}</Field>
    {entry.type === 'request' && <RequestDetail entry={entry} />}
    {entry.type === 'compaction' && <>
      <Field label="压缩方式">{data.compactor}</Field>
      <Field label="Token 变化">{count(data.tokens_before)} → {count(data.tokens_after)}</Field>
      <Field label="摘要 / 保留消息">{count(data.summarized_messages)} / {count(data.retained_messages)}</Field>
    </>}
    {entry.type === 'approval' && <Field label="授权对象">{data.tool}</Field>}
    {entry.type === 'skill' && <Field label="版本">{data.version}</Field>}
    {entry.type === 'gap' && <p>模型响应至工具调用之间没有足够的计时记录，不计入模型或工具耗时。</p>}
    {(['tool','reply','child'].includes(entry.type) || data.has_error || (entry.type === 'request' && !!entry.end && !entry.children.length)) && <Content {...props} />}
  </div>;
}
