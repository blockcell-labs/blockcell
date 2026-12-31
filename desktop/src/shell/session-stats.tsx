import { useEffect, useState, type ReactNode } from 'react';
import { Icon } from '../components/icons';
import { API } from '../lib/api';
import { formatBytes } from '../lib/format';
import { cacheBreakdown, type SessionReport } from '../lib/token-usage';
import { visibleInterval } from '../lib/visibility';

const count = (value?: number | null) => value == null ? '—' : value.toLocaleString('en-US');
const size = (value: number | null) => value == null ? '—' : formatBytes(value);
const percent = (value: number | null) => value == null ? '—' : `${value.toFixed(1)}%`;

function Row({ label, children, color }: { label: string; children: ReactNode; color?: string }) {
  return <div className="ctx-row">
    <span>{color && <i style={{ background: `var(--${color})` }} />}{label}</span><b>{children}</b>
  </div>;
}

function Usage({ usage }: { usage: SessionReport['usage'] }) {
  const cache = cacheBreakdown(usage);
  return <section className="insp-sec">
    <h4>Token 用量 <small>会话累计</small></h4>
    <div className="ctx-card">
      <div className="ctx-total"><strong>{count(usage.total)}</strong><span>缓存命中率 <b>{percent(cache.hit)}</b></span></div>
      {cache.hit !== null && <div className="tokenbar" aria-hidden="true">
        <i style={{ width: `${cache.hit}%`, background: 'var(--green)' }} />
        <i style={{ flex: 1, background: 'var(--blue)' }} />
      </div>}
      <Row label="输入合计">{count(usage.input)}</Row>
      <Row label="缓存读取" color="green">{count(usage.cache_read)}</Row>
      <Row label="未缓存输入" color="blue">{count(cache.uncached)}</Row>
      <Row label="缓存写入">{count(usage.cache_write)}</Row>
      <Row label="输出">{count(usage.output)}</Row>
    </div>
    <p className="insp-note">
      {usage.reported < usage.calls && `仅 ${usage.reported}/${usage.calls} 次调用上报总量。`}
      {cache.partial ? `仅 ${count(usage.cache_input)} 输入上报缓存明细，命中率与未缓存输入按此计算。`
        : '命中率按输入 Token 计算，缓存写入不重复计入。'}未上报显示 —。
    </p>
  </section>;
}

function Context({ request, usage }: SessionReport) {
  const tokens = request?.tokens;
  const parts = tokens ? [
    { label: '系统提示词', value: tokens.system, color: 'violet' },
    { label: '工具定义', value: tokens.tools, color: 'blue' },
    { label: '工具结果', value: tokens.tool_results, color: 'green' },
    { label: '用户消息与注入上下文', value: tokens.user, color: 'amber' },
    { label: '助手消息与工具调用', value: tokens.assistant, color: 'rust' },
  ] : [];
  const total = parts.reduce((sum, part) => sum + part.value, 0);
  return <section className="insp-sec">
    <h4>上下文占用 <small>最近一次主请求</small></h4>
    <div className="ctx-card">
      {tokens ? <>
        <div className="ctx-total">
          <strong>≈ {count(total)}</strong>
          {tokens.window > 0 && <span>配置窗口 {count(tokens.window)} · {percent(100 * total / tokens.window)}</span>}
        </div>
        <div className="tokenbar" aria-hidden="true">{parts.map(part => <i key={part.label}
          style={{ width: `${100 * part.value / Math.max(tokens.window, total, 1)}%`, background: `var(--${part.color})` }} />)}</div>
        {parts.map(part => <Row key={part.label} label={part.label} color={part.color}>{count(part.value)}</Row>)}
        {tokens.compact_at != null && <Row label="消息压缩阈值（独立配置）">{count(tokens.compact_at)}</Row>}
      </> : request && <>
        <Row label="系统提示词">{size(request.system_bytes)}</Row>
        <Row label="工具定义">{size(request.tool_bytes)}</Row>
        <Row label="用户消息">{size(request.user_bytes)}</Row>
        <Row label="助手与工具消息">{size(request.history_bytes)}</Row>
      </>}
      {request && <Row label="消息 / 可用工具">{count(request.messages)} / {count(request.tools)}</Row>}
      <Row label="上次模型上报的输入 Token">{count(usage.last_input)}</Row>
    </div>
    <p className="insp-note">{tokens ? '分项按请求组装时估算，可能与模型上报不同。' + (tokens.compact_at == null ? '' : '压缩按消息预算触发，不含工具定义。')
      : request ? '历史请求未记录分项 Token，按原始字节大小展示。' : '暂无请求快照。'}</p>
  </section>;
}

interface Props {
  agent: string; sessionId?: string; chatId?: string; running: boolean; live: boolean;
  turns: number; tools: number; rows: number; chars: number; partial: boolean;
}

export function SessionStats({ agent, sessionId, chatId, running, live, turns, tools, rows, chars, partial }: Props) {
  const [report, setReport] = useState<SessionReport>();
  const [failed, fail] = useState(false);
  const [version, refresh] = useState(0);
  const available = live && !!(sessionId || chatId);
  useEffect(() => {
    if (!available) return;
    const request = new AbortController();
    const query = new URLSearchParams(sessionId ? {session_id: sessionId} : {chat_id: chatId ?? ''});
    let pending = false;
    async function read() {
      if (pending) return;
      pending = true;
      try {
        const stats = await API.sessionStats(agent, query, request.signal);
        if (!stats?.usage) throw new Error('缺少会话统计');
        if (!request.signal.aborted) { setReport(stats); fail(false); }
      } catch {
        if (!request.signal.aborted) fail(true);
      } finally { pending = false; }
    }
    const timer = window.setTimeout(read, running ? 0 : 250);
    const stop = running ? visibleInterval(read, 5000) : undefined;
    return () => { window.clearTimeout(timer); stop?.(); request.abort(); };
  }, [available, agent, sessionId, chatId, running, version]);

  const activity = report?.activity;
  const usage = report?.usage;
  return <>
    <section className="insp-sec">
      <h4>会话统计 {available && <button className="icon-btn" aria-label="刷新会话统计" title="刷新会话统计"
        onClick={() => refresh(value => value + 1)}><Icon name="i-refresh" /></button>}</h4>
      <div className="ctx-card">
        <Row label="对话轮次">{count(activity?.turns ?? turns)}</Row>
        <Row label="已加载消息">{count(rows)} 条 · {count(chars)} 字符</Row>
        <Row label="模型调用">{count(usage?.calls)}{usage?.subagent_calls ? `（含子智能体 ${count(usage.subagent_calls)}）` : ''}</Row>
        <Row label="模型请求失败">{count(activity?.model_errors)}</Row>
        <Row label={partial && !activity ? '工具调用（已加载）' : '工具调用'}>{count(activity?.tool_calls ?? tools)}</Row>
        <Row label="工具未成功">{count(activity?.tool_errors)}{activity?.tool_calls ? ` · ${percent(100 * activity.tool_errors / activity.tool_calls)}` : ''}</Row>
        <Row label="上下文压缩">{count(activity?.compactions)}</Row>
      </div>
      {failed && <p className="insp-note" role="status">未能更新统计，请检查本机网关版本或稍后刷新。</p>}
    </section>
    {report && (report.usage.calls > 0 || report.request) ? <>
      {report.usage.calls > 0 && <Usage usage={report.usage} />}
      <Context {...report} />
    </> : <p className="insp-empty">{available && !report && !failed ? '正在读取用量…' : '暂无模型用量记录'}</p>}
  </>;
}
