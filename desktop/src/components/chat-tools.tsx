import { useEffect, useRef, useState } from 'react';
import { API, desktopMcp } from '../lib/api';
import { accessSummary, chatServices, type Directory } from '../lib/mcp';
import { store, useApp } from '../lib/store';
import { isTauri } from '../lib/tauri';
import { Icon } from './icons';
import { McpAccess } from './mcp-access';
import './chat-tools.css';

export function useChatTools(mentioning: boolean) {
  const app = useApp();
  const ready = isTauri() && app.live && app.conn === 'ready';
  const [open, setOpen] = useState(false);
  const [directory, setDirectory] = useState<Directory>();
  const [failed, setFailed] = useState(false);
  const active = ready && (open || mentioning);
  useEffect(() => {
    setDirectory(undefined);
    setFailed(false);
    if (!active) return;
    let cancelled = false;
    let timer: ReturnType<typeof setTimeout>;
    async function refresh() {
      try {
        const data = await desktopMcp<Directory>('list');
        if (!cancelled) { setDirectory(data); setFailed(false); }
      } catch {
        if (!cancelled) { setDirectory(undefined); setFailed(true); }
      }
      if (!cancelled) timer = setTimeout(refresh, 4000);
    }
    void refresh();
    return () => { cancelled = true; clearTimeout(timer); };
  }, [active, app.apiBase, app.agentId]);
  const services = chatServices(directory, app.agentId, store.disabledMcpServers);
  return {ready, open, setOpen, directory, agentId:app.agentId, services, failed, loading: !directory && !failed};
}

export function ChatTools({tools, focusComposer}: {tools: ReturnType<typeof useChatTools>; focusComposer:()=>void}) {
  const {open, setOpen, directory, agentId, services, failed, loading} = tools;
  const [grant, setGrant] = useState<{data:Directory; service:string}>();
  function openGrant(service: string) {
    if (!directory) return;
    setGrant({data:directory, service});
    setOpen(false);
  }
  const [connecting, setConnecting] = useState('');
  async function connect(name:string) {
    if (!directory || connecting) return;
    setConnecting(name);
    try { await desktopMcp('connect', {name, version:directory.version}); }
    catch (reason) { store.toast(String(reason)); }
    finally { setConnecting(''); }
  }
  const [query, setQuery] = useState('');
  const [builtins, setBuiltins] = useState<string[]>();
  const root = useRef<HTMLDivElement>(null);
  const trigger = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    if (!open) return;
    let cancelled = false;
    setQuery('');
    void API.tools().then(({tools}) => {
      if (!cancelled) setBuiltins(tools.map(tool => tool.name).filter(name => !name.includes('__') && !name.startsWith('mcp_')));
    }).catch(() => { if (!cancelled) setBuiltins([]); });
    function outside(event: Event) {
      if (!root.current?.contains(event.target as Node)) setOpen(false);
    }
    document.addEventListener('pointerdown', outside);
    document.addEventListener('focusin', outside);
    return () => {
      cancelled = true;
      document.removeEventListener('pointerdown', outside);
      document.removeEventListener('focusin', outside);
    };
  }, [open, setOpen]);
  const keyword = query.trim().toLowerCase();
  const matches = (name: string) => name.toLowerCase().includes(keyword);
  const visible = services.filter(service => matches(service.name) || service.tools.some(method => matches(`${service.name}__${method}`)));
  const excluded = store.disabledMcpServers.length;
  return <div ref={root} onKeyDown={event => {
    if (event.key === 'Escape') { event.stopPropagation(); setOpen(false); trigger.current?.focus(); }
  }}>
    <button ref={trigger} type="button" className="chip-btn" aria-expanded={open} aria-label="会话工具"
      title="管理当前会话的 MCP 工具" onClick={() => setOpen(!open)}>
      <Icon name="i-zap"/>工具{excluded > 0 && ` · 已关 ${excluded}`}
    </button>
    {open && <section className="cmenu show chat-tools" aria-label="会话工具">
      <header><b>会话工具</b><button type="button" onClick={() => store.openMcp()}>管理 MCP 服务 →</button></header>
      <p>按需自动调用，也可输入 @ 选择服务。开关仅影响本会话后续发送的消息，重启后恢复默认。</p>
      <input autoFocus type="search" placeholder="搜索服务或工具" value={query} onChange={event => setQuery(event.target.value)}
        onKeyDown={event => { if (event.key === 'Enter') event.preventDefault(); }}/>
      <div className="chat-tools-list">
        <b>MCP 服务{directory && ` · ${accessSummary(services)}`}</b>
        {failed ? <p>暂时无法读取服务，正在重试。</p> : loading ? <p>正在读取服务…</p> : !visible.length && <p>{services.length ? '没有匹配的服务' : '尚未添加 MCP 服务'}</p>}
        {visible.map(({name, tools, reason, enabled, pending, access}) => <article key={name}>
          <div><strong>{name}</strong><small>{reason === '未授权' ? '已连接 · 当前智能体未授权' : reason || (!enabled ? '本会话已关闭' : pending ? access : `已连接 · ${tools.length} 个工具可用`)}</small>
            {reason === '未授权' ? <button type="button" className="grant-mcp" onClick={() => openGrant(name)}>授权</button>
              : reason === '连接异常' || reason === '未连接' ? <button type="button" disabled={!!connecting} onClick={() => connect(name)}>
                {connecting === name ? '连接中…' : reason === '未连接' ? '连接' : '重新连接'}</button>
              : reason ? <button type="button" onClick={() => store.openMcp(name)}>查看配置</button>
              : <span className="mcp-chat-actions">
                  <button type="button" className="icon-btn" aria-label={`修改 ${name} 的授权`} title="修改授权" aria-haspopup="dialog" onClick={() => openGrant(name)}>
                    <Icon name="i-shield"/>
                  </button>
                  <input type="checkbox" role="switch" aria-label={`本会话启用 ${name}`} checked={enabled} onChange={() => store.toggleMcp(name)}/>
                </span>}
          </div>
          {!reason && <details open={!!keyword}><summary>查看工具</summary>{tools.filter(method => matches(name) || matches(`${name}__${method}`)).map(method => <code key={method}>{method}</code>)}</details>}
        </article>)}
        <details open={!!keyword}><summary>内置工具目录</summary><p>实际可用范围由智能体和权限策略决定。</p>
          {builtins?.filter(matches).map(name => <code key={name}>{name}</code>)}
          {!builtins?.length && <p>{builtins ? '暂无目录' : '正在读取…'}</p>}
        </details>
      </div>
    </section>}
    {grant && <McpAccess chat data={grant.data} agentId={agentId} service={grant.service}
      close={() => { setGrant(undefined); setOpen(true); }}
      saved={() => { setGrant(undefined); store.refresh('config'); focusComposer(); }}/>}
  </div>;
}
