import { useEffect, useRef, useState } from 'react';
import { Dropdown } from '../components/Dropdown';
import { ContextTarget } from '../components/context-menu';
import { Icon } from '../components/icons';
import { ActionSlot, RefreshAction } from '../components/page-actions';
import { Busy, Empty, LoadError } from '../components/ui';
import { API, desktopMcp, type ToolEntry } from '../lib/api';
import { toolActions } from '../lib/work-log';
import { readAgents } from '../lib/history';
import { accessSummary, chatServices, labels, serviceAccess, skillState, template, type Definition, type Directory } from '../lib/mcp';
import { store, useApp } from '../lib/store';
import { listModel } from '../lib/view-meta';
import { McpDialog, type Panel } from './mcp-dialog';
import { SkillsView } from './skills';
import './skills-tools.css';

const filters = { all: '全部服务', connected: '已连接', error: '异常', off: '已停用', pending: '待生效', idle: '未连接', connecting: '连接中' };

const failures = {
  auth: 'HTTP 认证失败，请检查 Authorization 请求头及访问权限。',
  spawn: '无法启动，请检查命令、工作目录和执行权限。',
  timeout: '启动超时，请检查网络、依赖安装和超时设置。',
  handshake: '握手或工具发现失败，请检查启动参数和凭据。',
  exit: '服务进程已退出或连接已断开。',
};

export default function SkillsTools() {
  const app = useApp();
  const [tab, setTab] = useState<'skills' | 'mcp' | 'builtin'>(store.mcpTarget !== undefined ? 'mcp' : 'skills');
  const mcp = tab === 'mcp';
  const builtin = tab === 'builtin';
  const [queries, setQueries] = useState({ skills: '', mcp: store.mcpTarget ?? '', builtin: '' });
  const [tools, setTools] = useState<ToolEntry[]>([]);
  const [toolError, setToolError] = useState('');
  const [reading, setReading] = useState(false);
  const [revisionKey, reloadTools] = useState(0);
  const [group, setGroup] = useState('');
  const [visibility, setVisibility] = useState('all');
  useEffect(() => {
    if (!builtin || !app.live) return;
    let active = true;
    setReading(true);
    setToolError('');
    void API.tools().then(result => {
      if (active) setTools(result.tools.filter(tool => !tool.name.includes('__')));
    }).catch(reason => { if (active) setToolError(String(reason)); })
      .finally(() => { if (active) setReading(false); });
    return () => { active = false; };
  }, [builtin, app.apiBase, app.live, revisionKey]);
  const [status, setStatus] = useState('all');
  const [filter, setFilter] = useState('all');
  const [expanded, expand] = useState(store.mcpTarget ?? '');
  useEffect(() => { store.mcpTarget = undefined; }, []);
  const [slot, setSlot] = useState<HTMLDivElement | null>(null);
  const [data, setData] = useState<Directory>();
  const [error, setError] = useState('');
  const [busy, setBusy] = useState(false);
  const [panel, setPanel] = useState<Panel>();
  const revision = useRef(0);
  const pane = useRef<HTMLDivElement>(null);
  const query = queries[tab];
  const services = data?.servers ?? [];
  const agents = readAgents(app.config);
  const current = data?.agents.find(agent => agent.id === app.agentId);
  const categories = listModel('skills', app)!;
  const entries = Object.entries(filters).map(([id, name]) => ({ id, name,
    count: services.filter(server => id === 'all' || (server.state === 'blocked' ? 'error' : server.state) === id).length,
  })).filter(item => item.count || ['all','connected','error','off',filter].includes(item.id));
  const keyword = query.trim().toLowerCase();
  const shown = services.filter(server => (filter === 'all' || filter === (server.state === 'blocked' ? 'error' : server.state)) &&
    [server.name, ...server.tools.map(tool => `${server.name}__${tool}`)].some(text => text.toLowerCase().includes(keyword)));

  async function load() {
    const request = ++revision.current;
    setBusy(true);
    try {
      const directory = await desktopMcp<Directory>('list');
      if (request === revision.current) { setData(directory); setError(''); }
    } catch (reason) {
      if (request === revision.current) { setError(String(reason)); setData(undefined); }
    } finally { if (request === revision.current) setBusy(false); }
  }

  useEffect(() => {
    if (app.live && app.conn === 'ready') void load();
    else { setData(undefined); setPanel(undefined); setBusy(false); }
    return () => { revision.current++; };
  }, [app.live, app.conn, app.apiBase]);

  useEffect(() => {
    if (!data || busy || panel || app.conn !== 'ready') return;
    let active = true;
    let polling = false;
    const request = revision.current;
    async function poll() {
      if (document.hidden || polling) return;
      polling = true;
      try {
        const next = await desktopMcp<Directory>('list');
        if (active && request === revision.current) { setData(next); setError(''); }
      } catch (reason) {
        if (active && request === revision.current) setError(String(reason));
      } finally { polling = false; }
    }
    const timer = window.setInterval(poll, services.some(server => server.state === 'connecting') ? 1500 : 8000);
    document.addEventListener('visibilitychange', poll);
    return () => { active = false; window.clearInterval(timer); document.removeEventListener('visibilitychange', poll); };
  }, [data, busy, panel, app.conn]);

  function clear() {
    setQueries(previous => ({...previous, [tab]: ''}));
    if (mcp) setFilter('all');
    else { setStatus('all'); store.setFilter('skills', 'all'); }
  }

  async function edit(name: string) {
    if (!data || busy) return;
    const request = ++revision.current;
    setBusy(true);
    try {
      const draft = await desktopMcp<Definition>('read', {name, version: data.version});
      if (request === revision.current) setPanel({type:'editor', draft, editing:true});
    } catch (reason) { store.toast(String(reason)); }
    finally { if (request === revision.current) setBusy(false); }
  }

  function resolve(name: string, action: string) {
    if (action === 'grant') setPanel({type:'permissions', service:name});
    else if (action === 'add') setPanel({type:'editor', draft:template(name), editing:false});
    else if (action === 'edit') void edit(name);
    else {
      setTab('mcp'); expand(name); setFilter('all'); setQueries({...queries, mcp:name});
      pane.current?.scrollTo(0,0);
    }
  }

  async function manage(action: 'connect' | 'quarantine' | 'toggle', name: string, enabled?: boolean) {
    if (!data || busy) return;
    if (action === 'quarantine' && !await store.confirmDialog({
      title: `隔离 ${name}？`,
      body: '原文件将保留在原目录并添加 .disabled 后缀，不会删除内容。修复后可恢复原文件名。',
      confirmLabel: '隔离文件', danger: true,
    })) return;
    setBusy(true);
    try {
      await desktopMcp(action, {name, enabled, version: data.version});
      await load();
    } catch (reason) { store.toast(String(reason)); setBusy(false); }
  }

  async function restart() {
    if (busy || !await store.confirmDialog({title:'重启本地网关？', body:'会中断进行中的对话、任务和服务。请确认已完成重要操作。',confirmLabel:'重启网关',danger:true})) return;
    setBusy(true);
    try {
      const { invoke } = await import('@tauri-apps/api/core');
      await invoke('restart_gateway');
    } catch (reason) { store.toast(String(reason)); }
    finally { setBusy(false); }
  }

  const connected = services.filter(server => server.state === 'connected');
  const agentPicker = <Dropdown label="当前智能体" value={app.agentId} choose={id=>store.setAgent(id)} items={agents.map(item=>({value:item.id,label:item.name}))} icon="i-cell"/>;
  const groupOf = (tool: ToolEntry) => tool.group || '其他';
  const groups = new Map<string, number>();
  for (const tool of tools) groups.set(groupOf(tool), (groups.get(groupOf(tool)) ?? 0) + 1);
  const toolRows = [{id:'', name:'全部工具', count:tools.length}, ...Array.from(groups, ([id,count]) => ({id, name:id, count}))];
  const matching = tools.filter(tool => (!group || groupOf(tool) === group) &&
    (visibility === 'all' || tool.visibility === visibility) &&
    [tool.name, toolActions.get(tool.name), tool.description, tool.group].some(value => value?.toLowerCase().includes(keyword)));
  const states = app.skills.map(skill => skillState(skill, data, app.agentId));
  const skillSummary = `${states.length} 个技能 · ${states.filter(state => state === 'on').length} 个已启用 · ${states.filter(state => state === 'config').length} 个待配置`;
  const summary = `${services.length} 个服务 · ${connected.length} 个已连接 · ${connected.reduce((sum, server) => sum + server.tools.length, 0)} 个工具`;
  return <>
    <aside className="list tools-sidebar" aria-label="技能与工具">
      <div className="list-head">
        <b>技能与工具</b>
        <div className="seg">{([['skills','技能'],['mcp','MCP 服务'],['builtin','内置工具']] as const).map(([id,label]) => <button key={id} aria-pressed={tab === id}
          className={tab === id ? 'on' : ''} onClick={() => {setTab(id);pane.current?.scrollTo(0,0);}}>{label}</button>)}</div>
        <label className="search"><Icon name="i-search"/><input id="listSearch" type="search" value={query} placeholder={builtin ? '搜索工具名称或说明' : mcp ? '搜索服务或工具' : '搜技能名或触发词'}
          onChange={event => setQueries({...queries, [tab]:event.target.value})}/><span className="kbd">⌘F</span></label>
      </div>
      <div className="list-label">{builtin ? '工具分类' : mcp ? '服务状态' : '技能分类'}</div>
      <div className="list-scroll">{(builtin ? toolRows : mcp ? entries : categories.rows).map(row => {
        const active = row.id === (builtin ? group : mcp ? filter : categories.active);
        return <button key={row.id} className={`sess${active ? ' active' : ''}`} aria-pressed={active}
          onClick={() => { if (builtin) setGroup(row.id); else if (mcp) setFilter(row.id); else store.setFilter('skills',row.id); pane.current?.scrollTo(0,0); }}>
          {builtin ? <Icon name="i-folder"/> : 'icon' in row ? <Icon name={row.icon}/> : <span className={`mcp-dot ${row.id}`}/>}
          <span className="s-txt">{row.name}</span><small>{row.count}</small>
        </button>;
      })}</div>
      {tab === 'skills' && <div className="list-foot">{agentPicker}</div>}
    </aside>
    <main className="pane tools-pane">
      <div className="pane-head"><div className="t"><h1>{builtin ? '内置工具' : mcp ? 'MCP 服务' : '技能'}</h1><div className="sub">{builtin ? `${matching.length} / ${tools.length} 个工具 · 可见性不代表执行授权` : mcp ? data ? summary : '管理本机外部工具和数据源' : skillSummary}</div></div>
        <div className="pane-actions" ref={setSlot}>
          {builtin ? <><Dropdown label="工具可见性" value={visibility} choose={setVisibility} items={[{value:'all',label:'全部状态'},{value:'visible',label:'默认可见'},{value:'discoverable',label:'按需发现'}]}/>
            <RefreshAction loading={reading} refresh={() => reloadTools(value => value + 1)}/></> : mcp ? <><RefreshAction loading={busy} refresh={load}/>
            <button className="btn" disabled={!data?.agents.length || busy} onClick={()=>setPanel({type:'permissions'})}><Icon name="i-shield"/>访问权限</button>
            <button className="btn" disabled={!data || busy} onClick={()=>setPanel({type:'import'})}>导入 JSON</button>
            <button className="btn primary" disabled={!data || busy} onClick={()=>setPanel({type:'picker'})}>＋ 添加服务</button></> :
            <Dropdown label="技能状态" value={status} choose={setStatus} items={[{value:'all',label:'全部状态'},{value:'on',label:'已启用'},{value:'off',label:'已停用'},{value:'config',label:'待配置'}]}/>}
        </div>
      </div>
      <div className="pane-body" ref={pane}>
        {data?.pending && <div className="mcp-notice">磁盘配置与运行状态不一致。请核对外部修改，重启后加载全部配置。<button className="btn" disabled={busy} onClick={restart}>重启网关</button></div>}
        {mcp && data?.invalid.map(file => <div className="mcp-notice" key={file}>配置异常：{file}，未加载该文件。<button className="btn" disabled={busy} onClick={()=>manage('quarantine',file)}>隔离文件</button></div>)}
        {builtin ? <section className="view builtin-tools">
          {!app.live ? <Empty title="请连接本地网关"/> : toolError ? <LoadError message={toolError} retrying={reading} onRetry={() => reloadTools(value => value + 1)}/> :
            reading ? <Busy label="正在读取内置工具"/> : !matching.length ? <Empty title="没有匹配的工具"/> : matching.map(tool =>
              <details key={tool.name} className="panel"><summary><b>{toolActions.get(tool.name) ?? tool.name}</b>
                <span className="tag">{groupOf(tool)}</span><span>{tool.visibility === 'visible' ? '默认可见' : tool.visibility === 'discoverable' ? '按需发现' : tool.visibility || '未声明'}</span>
              </summary><div className="panel-body"><code>{tool.name}</code><p>{tool.description || '暂无说明'}</p></div></details>)}
        </section> : !mcp ? <ActionSlot.Provider value={slot}><SkillsView key={app.agentId} query={query} clear={clear} status={status} directory={data} resolve={resolve}/></ActionSlot.Provider> :
          <section className="view mcp-view">
            {!app.live ? <Empty title="请连接本地网关" hint="演示模式不会启动或修改 MCP 服务。"/> : error ? <LoadError message={error} onRetry={load} retrying={busy}/> : !data ? <Busy label="读取服务…"/> : <>
              <div className="mcp-agent-bar">当前智能体 {agentPicker}<span>{accessSummary(chatServices(data,app.agentId,[]))}</span></div>
              {!shown.length ? <Empty icon="i-code" title={services.length ? '没有匹配的服务' : '连接第一个 MCP 服务'} hint={services.length ? '换个关键词或状态试试。' : '添加或导入 stdio、Streamable HTTP 服务，再为智能体授权。'}
                action={<button className="btn" onClick={services.length ? clear : ()=>setPanel({type:'picker'})}>{services.length ? '清除筛选' : '选择模板'}</button>}/> :
                <div className="panel">{shown.map(server => {
                  const {access, reason} = serviceAccess(server, current);
                  const waiting = reason === '未授权';
                  const details = () => expand(expanded === server.name ? '' : server.name);
                  return <ContextTarget key={server.name} label="MCP 服务操作" items={[
                    [expanded === server.name ? '收起详情' : '查看详情', details],
                    ['idle','error','connected'].includes(server.state) && [server.state === 'idle' ? '连接' : '重新连接', () => manage('connect', server.name), busy],
                    ['配置', () => edit(server.name), busy],
                    !!current && !current.blocked && [waiting ? '立即授权' : '管理权限', () => setPanel({type:'permissions', service:server.name}), busy],
                    [server.enabled ? '停用' : '启用', () => manage('toggle', server.name, !server.enabled), busy],
                  ]}><article className="mcp-service">
                  <div className="mcp-row"><span className="ci"><Icon name={server.name==='filesystem'?'i-files':'i-code'}/></span>
                    <div className="mcp-title"><b>{server.name}</b><small>{server.url ? `Streamable HTTP · ${server.url}` : `stdio · ${server.command}`} · {server.source} · {server.autoStart ? '自动连接' : '手动连接'}</small></div>
                    <span className={`pill ${server.state==='connected'?'run':server.state==='error'?'bad':server.state==='pending'?'wait':'idle'}`}>{labels[server.state]}</span>
                    <button className="btn ghost" aria-expanded={expanded===server.name} onClick={details}>{server.state==='connected'?`${server.tools.length} 个工具`:'详情'} <Icon name="i-chev-d"/></button>
                    {['idle','error'].includes(server.state) && <button className="btn" disabled={busy} onClick={()=>manage('connect',server.name)}>{server.state==='idle'?'连接':'重新连接'}</button>}
                    <button className="btn" disabled={busy} onClick={()=>edit(server.name)}>配置</button>
                    <button className={`switch${server.enabled?' on':''}`} role="switch" aria-label={`启用 ${server.name}`} aria-checked={server.enabled} disabled={busy} onClick={()=>manage('toggle',server.name,!server.enabled)}/>
                  </div>
                  <div className={`mcp-access-line${waiting ? ' waiting' : ''}`}>
                    <Icon name="i-shield"/><span>{waiting ? '当前智能体未授权，授权后即可使用' : reason === '策略已禁用' ? `${access} · 策略已禁用` : access}</span>
                    {current && !current.blocked && <button className={`btn ${waiting ? 'primary' : 'ghost'}`} disabled={busy}
                      onClick={()=>setPanel({type:'permissions',service:server.name})}>{waiting ? '立即授权' : '管理权限'}</button>}
                  </div>
                  {server.state==='error' && <div className="mcp-notice">{failures[server.failure ?? 'handshake']}<button className="btn" onClick={()=>edit(server.name)}>检查配置</button></div>}
                  {expanded===server.name && <div className="mcp-details">
                    {server.state==='connected' && <button className="btn ghost" disabled={busy} onClick={()=>manage('connect',server.name)}>重新连接</button>}
                    {server.tools.length ? server.tools.map(tool=><code key={tool}>{server.name}__{tool}</code>): <small>尚未发现可用工具。可在配置中单独测试连接。</small>}
                  </div>}
                </article></ContextTarget>;})}</div>}
              <p className="hint">服务在本机共享。启用服务和授权智能体是两个独立操作。</p>
            </>}
          </section>}
      </div>
    </main>
    {data && panel && <McpDialog panel={panel} data={data} open={setPanel} saved={next=>{
      setPanel(undefined);
      if (next) setData(next);
      else void load();
      store.refresh('config');
    }}/>}
  </>;
}
