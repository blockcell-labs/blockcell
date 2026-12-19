import { useEffect, useState } from 'react';
import { API } from '../lib/api';
import { decodePage } from '../lib/history';
import { Icon, type IconName } from './icons';
import type { ChatMessage, CodeLocation, SessionSummary, ToolCall } from '../lib/types';

const TOOL_ICON: Record<string, IconName> = {
  web_search: 'i-search',
  file_ops: 'i-file',
  shell_run: 'i-term',
  verify: 'i-term',
  lsp: 'i-search',
  send_mail: 'i-mail',
  cron_create: 'i-clock',
  db_query: 'i-db',
};

const STATUS_PILL: Record<ToolCall['status'], { cls: string; label: string }> = {
  run: { cls: 'run', label: '执行中' },
  ok: { cls: 'idle', label: '完成' },
  fail: { cls: 'bad', label: '失败' },
  rejected: { cls: 'wait', label: '未执行' },
  cancelled: { cls: 'idle', label: '已取消' },
  unknown: { cls: 'wait', label: '结果未确认' },
};

export function ToolCard({ tool: summary, onLocate, stub, session }: { tool: ToolCall; onLocate?: (target: CodeLocation) => void; stub?: ChatMessage; session?: SessionSummary }) {
  const [open, setOpen] = useState(false);
  const [detail, show] = useState<ToolCall | null>();
  const history = stub?.history;
  useEffect(() => {
    show(undefined);
    if (!open || !history || !stub || !session?.serverId) return;
    const request = new AbortController();
    void API.session(session.serverId,session.agent,{limit:1,before:history.turn+1,signal:request.signal}).then(page => {
      if (request.signal.aborted) return;
      const tools = decodePage(session,page,[stub])[0].flatMap(row=>row.tools ?? []);
      show(tools.find(item=>item.id===summary.id) ?? null);
    }).catch(()=>{ if (!request.signal.aborted) show(null); });
    return () => request.abort();
  }, [open,history,stub,session?.serverId,session?.agent,summary.id]);
  const tool = detail ?? summary;
  const icon = TOOL_ICON[tool.name] ?? 'i-zap';
  const pill = STATUS_PILL[tool.status];
  return (
    <div className={`card${open ? ' open' : ''}${tool.status === 'fail' ? ' fail' : ''}`}>
      <button className="card-head" onClick={() => setOpen((v) => !v)} aria-expanded={open}>
        <span className="tool-ico">
          <Icon name={icon} />
        </span>
        <span className="tool-name">{tool.name}</span>
        <span className="spacer" />
        <span className={`pill ${pill.cls}`} style={{ height: 17, fontSize: 9.5 }}>
          {pill.label}
        </span>
        {tool.duration && <span className="dur">{tool.duration}</span>}
        <Icon name="i-chev-d" className="ico chev" />
      </button>
      <div className="card-sum">{tool.summary}</div>
      {onLocate && tool.locations && <div className="tool-locations">
        {tool.locations.slice(0, open ? 16 : 2).map(target => {
          const label = `${target.path}:${target.line}${target.column ? `:${target.column}` : ''}`;
          return <button key={label} title={`在编辑器中打开 ${label}\n${target.message}`} onClick={() => onLocate(target)}>
            <b>{label}</b>{target.message && <span>{target.message}</span>}
          </button>;
        })}
        {!open && tool.locations.length > 2 && <button onClick={() => setOpen(true)}>另有 {tool.locations.length - 2} 处位置</button>}
      </div>}
      {open && history && !detail ? <div className="card-body">{detail===null?'读取失败，请重新展开':'正在读取执行详情…'}</div> : open && <div className="card-body">
        {tool.body && <pre className="code">{tool.body}</pre>}
        <div className="kv">
          <div className="kv-row">
            <span>工具</span>
            <b>{tool.name}</b>
          </div>
          {tool.environment && <div className="kv-row"><span>执行环境</span><b>{tool.environment}</b></div>}
          <div className="kv-row">
            <span>参数</span>
            <b className="tool-args">{tool.args || '未提供'}</b>
          </div>
          {tool.duration && (
            <div className="kv-row">
              <span>耗时</span>
              <b>{tool.duration}</b>
            </div>
          )}
        </div>
      </div>}
    </div>
  );
}
