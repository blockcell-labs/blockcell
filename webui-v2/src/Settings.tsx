import {useEffect, useState} from 'react'
import {Bell, Bot, Check, ChevronRight, Cpu, FolderOpen, LogOut, Monitor, RefreshCw, ShieldCheck} from 'lucide-react'
import {base, logout, signOut} from './api'
import {RemoteAccess} from './RemoteAccess'
import {connectionType, sameModel, type Model} from './preferences'
import type {Workspace} from './workspace'

export function usePreferences() {
  const [theme,setTheme] = useState(() => localStorage.getItem('web2.theme') || (localStorage.getItem('web2.dark') === 'true' ? '深色' : '浅色'))
  const [large,setLarge] = useState(() => localStorage.getItem('web2.large') === 'true')
  const [modifier,setModifier] = useState(() => localStorage.getItem('web2.modifier') === 'true')
  useEffect(() => {
    const scheme = matchMedia('(prefers-color-scheme: dark)')
    const apply = () => document.body.classList.toggle('dark',theme === '深色' || (theme === '跟随系统' && scheme.matches))
    apply()
    scheme.addEventListener('change',apply)
    return () => scheme.removeEventListener('change',apply)
  },[theme])
  return {theme,large,modifier,
    appearance:(value:string) => {localStorage.setItem('web2.theme',value); setTheme(value)},
    size:(value:boolean) => {localStorage.setItem('web2.large',String(value)); setLarge(value)},
    shortcut:(value:boolean) => {localStorage.setItem('web2.modifier',String(value)); setModifier(value)},
  }
}

function Choice({label,options,value,choose}:{label:string;options:string[];value:string;choose:(value:string)=>void}) {
  return <div className="row setting">{label}<div className="seg" role="group" aria-label={label}>{options.map(option =>
    <button key={option} aria-pressed={option === value} className={option === value ? 'active' : ''} onClick={() => choose(option)}>{option}</button>)}</div></div>
}

export function Settings({workspace,preferences,show}:{workspace:Workspace;preferences:ReturnType<typeof usePreferences>;show:(title:string)=>void}) {
  const shortcut = '⌘ / Ctrl + Enter'
  const [leaving,setLeaving] = useState<'idle'|'pending'|'failed'>('idle')
  return <div className="preferences">
    <div className="section">通用</div>
    <Choice label="外观" options={['跟随系统','浅色','深色']} value={preferences.theme} choose={preferences.appearance}/>
    <Choice label="会话字号" options={['标准','大号']} value={preferences.large ? '大号' : '标准'} choose={value => preferences.size(value === '大号')}/>
    <Choice label="发送快捷键" options={['Enter',shortcut]} value={preferences.modifier ? shortcut : 'Enter'} choose={value => preferences.shortcut(value === shortcut)}/>
    <div className="section">会话与连接</div>
    <button className="option" onClick={() => show('选择智能体')}><Bot/><span className="grow cut">智能体<small>{workspace.agentName}</small></span><ChevronRight/></button>
    <button className="option" onClick={() => show('默认模型')}><Cpu/><span className="grow cut">默认模型<small>{workspace.preferred ? `${workspace.preferred.provider} / ${workspace.preferred.model}` : '自动选择'}</small></span><ChevronRight/></button>
    {workspace.supportsProjects && <button className="option" onClick={() => show('项目')}><FolderOpen/><span className="grow">已授权项目<small>{workspace.projects.length} 个项目</small></span><ChevronRight/></button>}
    <button className="option" onClick={() => show('设备与安全')}><Monitor/><span className="grow cut">设备与安全<small>{new URL(base).host} · {workspace.connectionLabel}</small></span><ChevronRight/></button>
    <button className="option" onClick={() => show('任务提醒与安装')}><Bell/><span className="grow">任务提醒与安装</span><ChevronRight/></button>
    <button className="option negative" disabled={leaving === 'pending'} onClick={() => {
      setLeaving('pending')
      void signOut().catch(() => setLeaving('failed'))
    }}><LogOut/>{leaving === 'pending' ? '正在退出…' : '退出登录'}</button>
    {leaving === 'failed' && <p role="alert">无法确认是否已退出登录。请重试，或<button className="negative" onClick={logout}>仅退出当前页面</button></p>}
  </div>
}

export function Choices({workspace,dialog,close,switchAgent}:{workspace:Workspace;dialog:string;close:()=>void;switchAgent:(id:string)=>void}) {
  const [query,setQuery] = useState('')
  const agents = dialog === '选择智能体', preferred = dialog === '默认模型'
  const selected = preferred ? workspace.preferred : workspace.override
  const matches = (name:string) => name.toLowerCase().includes(query.trim().toLowerCase())
  const models = workspace.models.filter(item => matches(`${item.provider} / ${item.model}`))
  const profiles = workspace.agents.filter(item => matches(`${item.name} ${item.id}`))
  const uploading = [...workspace.chats.values()].some(chat => chat.uploading)
  function choose(model?:Model|null) {
    workspace.chooseModel(model,preferred)
    close()
  }
  const error = agents ? workspace.agentError : workspace.modelError
  return <>
    <div className="row choiceHead"><span className="muted grow">{agents ? '切换后回到该智能体上次打开的会话。' : preferred ? `仅影响本浏览器中「${workspace.agentName}」未单独指定模型的会话。` : '仅对本会话的下一次及后续发送生效。'}</span>
      <button className="icon" title="刷新列表" disabled={workspace.refreshing} onClick={() => workspace.refreshChoices()}><RefreshCw className={workspace.refreshing ? 'busy' : ''}/></button></div>
    {error && <p className="negative">{error}，请刷新列表。</p>}
    {(query || (agents ? workspace.agents : workspace.models).length > 5) && <input className="field" placeholder={agents ? '搜索智能体' : '搜索模型或提供商'} value={query} onChange={event => setQuery(event.target.value)}/>}
    {agents ? <>
      {profiles.map(item => <button className="option" disabled={uploading} key={item.id} onClick={() => {close(); if (item.id !== workspace.agent) switchAgent(item.id)}}><Bot/><span className="grow cut">{item.name}{item.name !== item.id && <small>{item.id}</small>}</span>{item.id === workspace.agent && <Check/>}</button>)}
      {!profiles.length && <p className="muted">没有匹配的智能体</p>}
      <p className="muted">{uploading ? '请等待当前消息发送完毕。' : '已接收任务继续执行。草稿和附件仅在此页面内保留，刷新或退出后清除。'}</p>
    </> : <>
      {!preferred && <button className="option" onClick={() => choose()}><Bot/><span className="grow cut">跟随默认模型<small>{workspace.preferred?.model || '自动选择'}</small></span>{selected === undefined && <Check/>}</button>}
      <button className="option" onClick={() => choose(null)}><Cpu/><span className="grow">自动选择<small>根据可用模型自动分配</small></span>{(selected === null || (preferred && selected === undefined)) && <Check/>}</button>
      {models.map(item => <button className="option" key={JSON.stringify(item)} onClick={() => choose(item)}><Cpu/><span className="grow cut">{item.model}<small>{item.provider}</small></span>{sameModel(selected,item) && <Check/>}</button>)}
      {!models.length && !workspace.refreshing && !error && <p className="muted">{query ? '没有匹配的模型' : '当前智能体没有可手动选择的模型。'}</p>}
    </>}
  </>
}

export function Device({workspace}:{workspace:Workspace}) {
  const [checking,setChecking] = useState(false)
  const [result,setResult] = useState('')
  const transport = connectionType(base)
  async function check() {
    setChecking(true)
    setResult('')
    try { await workspace.checkHealth(); setResult('连接正常') }
    catch { setResult('连接失败，请检查网络和服务状态') }
    finally { setChecking(false) }
  }
  return <div className="preferences">
    <div className="row device"><Monitor/><div className="grow cut"><b>{new URL(base).host}</b><small>BlockCell · {workspace.health?.version || '版本未知'}</small></div><span className={workspace.online ? 'good' : 'rust'}>{workspace.connectionLabel}</span></div>
    <div className="setting row">连接方式<span>{transport === 'encrypted' ? 'HTTPS 加密' : transport === 'local' ? '本机 HTTP' : 'HTTP 未加密'}</span></div>
    <div className="setting row">上次请求耗时<span>{workspace.latency === undefined ? '未检测' : `${workspace.latency} ms`}</span></div>
    <div className="setting row">任务回执<span>{workspace.supportsRuns ? '支持断线恢复' : '旧版连接模式'}</span></div>
    <div className="setting row">授权项目<span>{workspace.supportsProjects ? `${workspace.projects.length} 个` : '当前版本不支持'}</span></div>
    {(transport === 'plain' || connectionType(location.origin) === 'plain') && <p className="negative">当前连接未加密，请改用 HTTPS，避免密码和对话内容泄露。</p>}
    <button className="outline" disabled={checking} onClick={check}><RefreshCw className={checking ? 'busy' : ''}/>{checking ? '检测中…' : '检测连接'}</button>
    <p role="status" className="muted">{result}</p>
    <RemoteAccess/>
    <p className="row muted"><ShieldCheck/>退出或撤销登录会断开该登录的连接，不会取消已接收的任务或关页推送。</p>
  </div>
}
