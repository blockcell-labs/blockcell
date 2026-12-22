import { useState } from 'react';
import { createPortal } from 'react-dom';
import { desktopMcp } from '../lib/api';
import { labels, serviceAccess, type Directory, type McpAgent, type Server } from '../lib/mcp';
import { store } from '../lib/store';
import { Dropdown } from './Dropdown';
import { Modal } from './ui';
import './mcp-access.css';

type Props = {
  data: Directory;
  agentId: string;
  service?: string;
  suggestedTool?: string;
  chat?: boolean;
  close: () => void;
  saved: (next?:Directory) => void;
};

export function McpAccess({data, agentId, service, suggestedTool, chat, close, saved}: Props) {
  const [id, setId] = useState(agentId);
  const [target, setTarget] = useState(service);
  const [query, setQuery] = useState('');
  const agent = data.agents.find(entry => entry.id === id);
  const server = data.servers.find(entry => entry.name === target);
  const picker = chat ? <b>当前智能体 · {id}</b> : <Dropdown label="授权给智能体" caption={`智能体 · ${id}`} value={id}
    items={data.agents.map(entry => ({value:entry.id, label:entry.id}))} choose={setId} icon="i-cell"/>;
  const visible = data.servers.filter(entry => entry.name.toLowerCase().includes(query.trim().toLowerCase()));
  return createPortal(server && agent ? <ServiceGrant key={`${id}:${server.name}`} data={data} server={server} agent={agent}
    close={service ? close : () => setTarget(undefined)} saved={saved} picker={picker} suggestedTool={suggestedTool} /> :
    <Modal title="MCP 访问权限" width={540} onClose={close} footer={<><span className="spacer"/><button className="btn" onClick={close}>完成</button></>}>
      <div className="mcp-access">
        {picker}
        <input type="search" placeholder="搜索 MCP 服务" aria-label="搜索 MCP 服务" value={query} onChange={event => setQuery(event.target.value)}/>
        {!agent || agent.blocked ? <p>当前智能体未启用 MCP 插件。</p> : null}
        {!visible.length && <p>{data.servers.length ? '没有匹配的服务' : '请先添加 MCP 服务'}</p>}
        {visible.map(entry => {
          const access = serviceAccess(entry, agent);
          return <div className="access-row" key={entry.name}>
            <div><b>{entry.name}</b><small>{labels[entry.state]} · {access.access}</small></div>
            <button className="btn" disabled={!agent || agent.blocked} onClick={() => setTarget(entry.name)}>
              {access.access === '未授权' ? '授权' : '管理权限'}
            </button>
          </div>;
        })}
      </div>
    </Modal>, document.body);
}

function ServiceGrant({data, agent, server, picker, close, saved, suggestedTool}: Pick<Props, 'data'|'close'|'saved'|'suggestedTool'> & {
  agent: McpAgent; server: Server; picker: React.ReactNode;
}) {
  const {name, tools} = server;
  const {configured, selected, access} = serviceAccess(server, agent);
  const existing = configured || selected.length > 0 || access !== '未授权';
  const [scope, setScope] = useState<'all'|'selected'|'none'>(configured ? 'all' : 'selected');
  const denied = (method: string) => agent.deniedTools?.includes(`${name}__${method}`);
  const [checked, setChecked] = useState(() => suggestedTool && tools.includes(suggestedTool) && !denied(suggestedTool) && !selected.includes(suggestedTool)
    ? [...selected, suggestedTool] : selected);
  const [query, setQuery] = useState('');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const options = [...new Set([...tools, ...selected])];
  const visible = options.filter(method => method.toLowerCase().includes(query.trim().toLowerCase()));
  const selectable = visible.filter(method => !denied(method) && tools.includes(method));
  const allChecked = selectable.every(method => checked.includes(method));
  const unchanged = scope === 'all' ? configured : scope === 'selected' && !configured &&
    checked.length === selected.length && checked.every(method => selected.includes(method));
  const disabled = busy || agent.blocked || unchanged || (scope === 'selected' && !checked.length);

  async function save() {
    if (disabled) return;
    setBusy(true);
    setError('');
    try {
      await desktopMcp('grant_service', {version:data.version, expected:data.expected, name:agent.id,
        service:name, scope, tools:scope === 'selected' ? checked : []});
    } catch (reason) {
      setError(reason instanceof Error ? reason.message : String(reason));
      setBusy(false);
      return;
    }
    let refreshed: Directory | undefined;
    try {
      const next = await desktopMcp<Directory>('list');
      refreshed = next;
      const updated = next.servers.find(entry => entry.name === name);
      const current = next.agents.find(entry => entry.id === agent.id);
      if (!updated || !current) throw new Error();
      const result = serviceAccess(updated, current);
      store.toast(`${name} · ${result.pending ? result.access : scope === 'none' ? '已撤销授权' : result.reason || result.access}`);
    } catch { store.toast('权限已保存，暂时无法核对生效状态，请刷新后查看。'); }
    saved(refreshed);
  }

  return <Modal title={existing ? '管理 MCP 权限' : '授权 MCP 服务'} width={520} onClose={() => { if (!busy) close(); }} footer={<>
    <span className="spacer"/><button className="btn" disabled={busy} onClick={close}>取消</button>
    <button className={`btn ${scope === 'none' ? 'danger' : 'primary'}`} disabled={disabled} onClick={save}>
      {busy ? '正在保存…' : scope === 'none' ? '确认撤销' : existing ? '保存权限' : '确认授权'}
    </button>
  </>}>
    <fieldset className="mcp-access" disabled={busy}>
      <div className="access-row"><div><b>{name}</b><small>{labels[server.state]} · {tools.length} 个工具 · {access}</small></div>{picker}</div>
      <p>授权对该智能体的所有会话生效，不改变会话开关或工具审批策略。</p>
      {agent.blocked ? <p role="alert">此智能体未启用 MCP 插件。</p> : <>
        <label><input type="radio" name="mcp-scope" checked={scope === 'all'} onChange={() => setScope('all')}/>全部工具（包括今后新增的工具）</label>
        <label><input type="radio" name="mcp-scope" checked={scope === 'selected'} onChange={() => setScope('selected')}/>指定工具 · 已选 {checked.length} 项</label>
        {scope === 'selected' && <>
          {!options.length ? <p>连接服务并发现工具后，才能逐项选择。</p> : <>
            <input type="search" placeholder="搜索工具" aria-label="搜索工具" value={query} onChange={event => setQuery(event.target.value)}/>
            {!!selectable.length && <label><input type="checkbox" checked={allChecked}
              onChange={() => setChecked(allChecked ? checked.filter(method => !selectable.includes(method)) : [...new Set([...checked,...selectable])])}/>
              {query.trim() ? '全选匹配工具' : '全选当前工具'}（不含后续新增工具）</label>}
            <div className="access-methods">
              {!visible.length && <p>没有匹配的工具</p>}
              {visible.map(method => <label key={method}>
                <input type="checkbox" checked={checked.includes(method)} disabled={denied(method) && !checked.includes(method)}
                  onChange={event => setChecked(event.target.checked ? [...checked,method] : checked.filter(item => item !== method))}/>
                {method}{denied(method) ? '（策略禁用）' : !tools.includes(method) ? '（当前未发现）' : ''}
              </label>)}
            </div>
          </>}
        </>}
        {scope === 'all' && !!tools.length && <details><summary>查看工具（{tools.length}）</summary>
          <div className="access-methods">{tools.map(method => <p key={method}>{method}{denied(method) && '（策略禁用）'}</p>)}</div>
        </details>}
        {existing && <label><input type="radio" name="mcp-scope" checked={scope === 'none'} onChange={() => setScope('none')}/>撤销此服务的全部权限（含单项授权）</label>}
      </>}
      {error && <p role="alert">{error}</p>}
    </fieldset>
  </Modal>;
}
