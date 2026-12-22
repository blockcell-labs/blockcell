import { useState } from 'react';
import { McpAccess } from '../components/mcp-access';
import { Modal } from '../components/ui';
import { RunElapsed } from '../components/run-elapsed';
import { desktopMcp } from '../lib/api';
import { isHttp, parseServer, parseServers, template, templates, type Definition, type Directory } from '../lib/mcp';
import { store, useApp } from '../lib/store';

export type Panel = {type:'picker' | 'import'} | {type:'permissions'; service?:string} | {type:'editor'; draft:Definition; editing:boolean; fixedName?:boolean};
type Props = { panel:Panel; data:Directory; open:(panel?:Panel)=>void; saved:(next?:Directory)=>void };

export function McpDialog({panel, data, open, saved}: Props) {
  const {agentId} = useApp();
  const [text,setText] = useState('');
  const [error,setError] = useState('');
  const [batch,setBatch] = useState<Definition[]>([]);
  const [busy,setBusy] = useState(false);
  function review(draft: Definition) { setText(''); open({type:'editor',draft,editing:false}); }
  function check() {
    setError('');
    try {
      const entries = parseServers(text);
      if (entries.length === 1) return review(entries[0]);
      setBatch(entries);
    } catch (reason) { setError((reason as Error).message); }
  }
  async function saveBatch() {
    setBusy(true);
    try {
      await desktopMcp('import',{version:data.version,definitions:batch});
      saved();
      store.toast(`已导入 ${batch.length} 个服务，请检查配置后逐个启用`);
    } catch (reason) { setError((reason as Error).message); setBusy(false); }
  }
  if (panel.type === 'editor') return <Editor draft={panel.draft} editing={panel.editing} fixedName={panel.fixedName} data={data} close={()=>open()} saved={saved}/>;
  if (panel.type === 'permissions') return <McpAccess data={data} agentId={agentId} service={panel.service} close={()=>open()} saved={saved}/>;
  if (panel.type === 'picker') return <Modal title="添加 MCP 服务" width={560} onClose={()=>open()} footer={<>
    <button className="btn ghost" onClick={()=>open({type:'import'})}>导入 JSON</button><span className="spacer"/><button className="btn" onClick={()=>open()}>取消</button>
  </>}>
    <p className="hint">通过 Streamable HTTP 连接已有服务，或选择 stdio 模板启动本地进程。</p>
    <div className="mcp-templates">{templates.map(([name,label,desc])=><button key={name} onClick={()=>review(template(name))}><b>{label}</b><small>{desc}</small></button>)}</div>
  </Modal>;
  if (batch.length) {
    const conflicts = new Set(data.servers.map(server => server.name));
    return <Modal title={`检查 ${batch.length} 个 MCP 服务`} width={550} onClose={()=>{if(!busy)open();}} footer={<>
      <button className="btn" disabled={busy} onClick={()=>{setBatch([]);setError('');}}>返回修改</button><span className="spacer"/>
      <button className="btn primary" disabled={busy || batch.some(item=>conflicts.has(item.name))} onClick={saveBatch}>导入并保持停用</button>
    </>}>
      <p className="hint">不会启动进程、连接网络或覆盖已有服务。凭据会以明文保存在本机 JSON 中。</p>
      {batch.map(entry=><p className="mcp-check" key={entry.name}><b>{entry.name}</b>
        {isHttp(entry) ? `HTTP · ${entry.url}` : `stdio · ${entry.command}`}
        {conflicts.has(entry.name) && <span className="mcp-error">已存在，请更名</span>}</p>)}
      {error && <p role="alert" className="mcp-error">{error}</p>}
    </Modal>;
  }
  return <Modal title="导入 MCP 服务" width={550} onClose={()=>open()} footer={<>
    <span className="spacer"/><button className="btn" onClick={()=>open()}>取消</button>
    <button className="btn primary" disabled={!text.trim()} onClick={check}>检查配置 →</button>
  </>}>
    <label className="field">粘贴单个服务或 mcpServers JSON<textarea rows={10} value={text} placeholder={'{\n  "mcpServers": {\n    "notes": {\n      "type": "streamable-http",\n      "url": "http://127.0.0.1:7420/mcp"\n    }\n  }\n}'} spellCheck={false} onChange={event=>{setText(event.target.value);setError('');}}/></label>
    <p className="hint">支持 stdio 和 Streamable HTTP。检查时不会执行命令或连接服务。粘贴区域会显示原文，请留意凭据。</p>
    {error && <p role="alert" className="mcp-error">{error}</p>}
  </Modal>;
}

type DialogProps = {data:Directory; close:()=>void; saved:()=>void};

function sensitiveArgument(args: string[], index: number) {
  const flag = /(?:token|secret|password|api[-_]?key|authorization|credential)/i;
  return /:\/\/[^/]*@/.test(args[index]) || flag.test(args[index - 1] ?? '') ||
    (args[index].includes('=') && flag.test(args[index].split('=')[0]));
}

function Editor({draft, editing, fixedName, data, close, saved}: DialogProps & {draft:Definition;editing:boolean;fixedName?:boolean}) {
  const [form,setForm] = useState(draft);
  const http = isHttp(form);
  const initialValues = http ? draft.headers : draft.env;
  const [variables,setVariables] = useState(Object.entries(initialValues ?? {}));
  const [pending,setPending] = useState<{action:'save'|'test'|'remove'; started:number}>();
  const busy = !!pending;
  const testing = pending?.action === 'test';
  const [error,setError] = useState('');
  const [tools,setTools] = useState<string[]>();
  const [configChanged,setConfigChanged] = useState(false);
  const dirty = configChanged || (form.enabled ?? true) !== (draft.enabled ?? true);
  const args = form.args ?? [];
  function update(patch:Partial<Definition>) {
    setForm(previous=>({...previous,...patch}));
    if (patch.enabled === undefined) setConfigChanged(true);
    setError('');setTools(undefined);
  }
  function updateVariables(next:[string,string|null][]){setVariables(next);update({});}
  async function dismiss(){
    if(busy)return;
    if(!dirty||await store.confirmDialog({title:'放弃配置修改？',body:'未保存的配置将丢失。',danger:true,confirmLabel:'放弃更改'}))close();
  }
  async function submit(action:'save'|'test'|'remove') {
    if (busy) return;
    setError('');setTools(undefined);
    try {
      const name=form.name.trim();
      if(action==='remove') {
        const affected=data.agents.filter(agent=>agent.servers.includes(name)||agent.tools.some(tool=>tool.startsWith(`${name}__`)));
        if(!await store.confirmDialog({title:`移除 ${name}？`,body:`将停止服务并移除所有相关授权，涉及 ${affected.length} 个已启用智能体。不会删除外部数据。`,danger:true,confirmLabel:'移除服务'}))return;
        setPending({action,started:Date.now()});
        await desktopMcp('remove',{name,version:data.version,expected:data.expected});saved();return;
      }
      if(!editing && data.servers.some(server=>server.name===name))throw new Error('标识已存在，请更换服务标识。');
      const env=Object.fromEntries(variables.map(([key,value])=>[key.trim(),value]));
      if(new Set(variables.map(([key])=>http ? key.trim().toLowerCase() : key.trim())).size!==variables.length)throw new Error(http?'请求头名称重复。':'环境变量名称重复。');
      if(!editing && args.some(arg=>!arg.trim()))throw new Error('请填写启动参数或移除空行。');
      if(!editing && Object.values(env).some(value=>!value))throw new Error(http?'请填写请求头值或移除空项。':'请填写变量值，或移除空项以继承本机环境。');
      const updated=http ? {...form,name,url:form.url?.trim(),headers:env} : {...form,name,command:form.command?.trim(),env};
      if (http && editing && updated.url !== draft.url && Object.values(env).includes(null)) throw new Error('修改服务地址后，请重新填写或移除原请求头。');
      const definition=editing ? updated : parseServer(JSON.stringify(updated));
      if(action==='save' && definition.enabled!==false && (!editing || configChanged)){
        if(!await store.confirmDialog({title:'保存并启用此服务？',
          body:http ? `连接 ${definition.url} 时将发送已配置的请求头。请确认地址可信。` : `${(definition.autoStart ?? data.defaults.autoStart) ? '将立即启动' : '手动连接时将运行'} ${definition.command}。该进程使用本机用户权限，可访问文件与网络。仅在信任命令、参数和软件包时继续。`,
          confirmLabel:'保存配置',danger:true}))return;
      }
      setPending({action,started:Date.now()});
      const result=await desktopMcp<{tools:string[]}>(action,{version:data.version,name,editing,definition});
      if(action==='test')setTools(result.tools);else saved();
    } catch(reason){setError((reason as Error).message);} finally {setPending(undefined);}
  }
  return <Modal title={editing?'配置 MCP 服务':'添加 MCP 服务'} sub={http?'Streamable HTTP':'stdio'} onClose={dismiss} width={600} footer={<>
    {testing && <div className="mcp-test-progress">
      <span role="status">正在连接并发现工具…</span><span><RunElapsed since={pending.started}/></span>
      <div role="progressbar" aria-label="测试连接"/>
    </div>}
    {editing && <button className="btn ghost mcp-error" disabled={busy} onClick={()=>submit('remove')}>移除</button>}
    <span className="spacer"/><button className="btn" disabled={busy} onClick={dismiss}>取消</button>
    <button className="btn" disabled={busy} onClick={()=>submit('test')}>{testing?'测试中…':'测试连接'}</button>
    <button className="btn primary" disabled={busy || (editing&&!dirty)} onClick={()=>submit('save')}>保存配置</button>
  </>}>
    <fieldset className="mcp-form" disabled={busy}>
      <div className="field-row"><label className="field">服务标识<input value={form.name} readOnly={editing || fixedName} onChange={event=>update({name:event.target.value})}/></label>
        {http ? <label className="field">服务地址<input type="url" value={form.url??''} placeholder="https://example.org/mcp" onChange={event=>update({url:event.target.value})}/></label> :
          <label className="field">启动命令<input value={form.command??''} placeholder="npx、uvx 或可执行文件路径" onChange={event=>update({command:event.target.value})}/></label>}</div>
      {http ? <p className="hint">仅 localhost 和回环 IP 允许 HTTP，其他地址须用 HTTPS。请用请求头传递凭据。</p> : <><b>启动参数</b>
      {args.map((arg,index)=><div key={index} className="field mcp-pair">
        <input aria-label={`参数 ${index+1}`} autoComplete="off" type={sensitiveArgument(args,index)?'password':'text'} value={arg} placeholder={form.name==='filesystem'?'允许访问的目录绝对路径':form.name==='sqlite'?'数据库绝对路径':form.name==='postgres'?'数据库连接地址':'一个参数，可包含空格'}
          onChange={event=>update({args:args.map((value,position)=>position===index?event.target.value:value)})}/>
        <button className="icon-btn" aria-label="删除参数" onClick={()=>update({args:args.filter((_,position)=>position!==index)})}>×</button></div>)}
      <button className="btn ghost" onClick={()=>update({args:[...args,'']})}>＋ 添加参数</button></>}
      <div><b>{http?'请求头 Headers':'环境变量'}</b></div>
      {variables.map(([key,value],index)=><div key={index} className="field mcp-pair">
        <input aria-label={http?'请求头名称':'变量名'} placeholder={http?'Authorization':'变量名'} value={key} readOnly={value===null} onChange={event=>updateVariables(variables.map((pair,position)=>position===index?[event.target.value,value]:pair))}/>
        <input aria-label={http?'请求头值':'变量值'} placeholder={value===null?'已配置，输入以替换':http?'Bearer …':'变量值'} type="password" autoComplete="off" value={value??''} onChange={event=>updateVariables(variables.map((pair,position)=>position===index?[key,event.target.value || (initialValues?.[key]===null ? null : '')]:pair))}/>
        <button className="icon-btn" aria-label={http?'删除请求头':'删除变量'} onClick={()=>updateVariables(variables.filter((_,position)=>position!==index))}>×</button></div>)}
      <button className="btn ghost" onClick={()=>updateVariables([...variables,['','']])}>＋ 添加{http?'请求头':'变量'}</button>
      <p className="hint">{http?'请求头以明文保存在本机 JSON 中，重新打开时隐藏原值。':'变量值以明文保存在本机 JSON 中，不会展开变量引用。建议优先使用进程继承的环境变量。'}</p>
      <details><summary>高级设置</summary>
        {!http && <label className="field">工作目录<input value={form.cwd??''} placeholder="默认目录" onChange={event=>update({cwd:event.target.value||null})}/></label>}
        <div className="field-row">{(['startupTimeoutSecs','callTimeoutSecs'] as const).map(key=><label key={key} className="field">{key==='startupTimeoutSecs'?'启动':'调用'}超时（秒）
          <input type="number" min="1" max="86400" placeholder={String(data.defaults[key])} value={form[key]??''} onChange={event=>update({[key]:event.target.value?Number(event.target.value):null})}/></label>)}</div>
      </details>
      <div className="field-row"><label className="mcp-check"><input type="checkbox" checked={form.enabled??true} onChange={event=>update({enabled:event.target.checked})}/>启用服务</label>
        <label className="mcp-check"><input type="checkbox" checked={form.autoStart??data.defaults.autoStart} onChange={event=>update({autoStart:event.target.checked})}/>{http?'自动连接':'随网关启动'}</label></div>
      {!busy && !tools && !error && <p className="hint">{http?'测试会立即向该地址发送已配置的请求头。':'测试会以当前用户权限运行本地命令，请先核对命令和参数。'}</p>}
      {busy && !testing && <p role="status">正在处理…</p>}
      {tools && <p role="status">测试通过 · 发现 {tools.length} 个工具：{tools.join('、')}</p>}
      {error && <p role="alert" className="mcp-error">{error}</p>}
    </fieldset>
  </Modal>;
}
