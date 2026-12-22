import {useEffect, useState} from 'react'
import {ArrowLeft, Download, FileText, Folder, RefreshCw, Wrench} from 'lucide-react'
import {api, download} from './api'
import {lineDiff} from './changes'
import {toolsUsed} from './session'
import type {Chat} from './workspace'
import {TextPreview} from './OutputPanel'

type Entry = {name:string; directory:boolean; size:number}
type Change = {path:string; run:string; created:boolean; time:number}
type View = {action:'list'|'preview'|'changes'|'diff'|'steps'; path:string; run?:string}
type Data = {items?:Entry[]; truncated?:boolean; text?:string; changes?:Change[]; before?:string|null; after?:string}
const tabs = [['list','项目文件'],['changes','代码变更'],['steps','执行过程']] as const

export function ProjectPanel({chat,agent,project}:{chat:Chat;agent:string;project:string}) {
  const [view,change] = useState<View>({action:'list',path:''})
  const [result,setResult] = useState<{view:View; data?:Data; error?:string}>()
  const [notice,setNotice] = useState('')
  const {action,path,run} = view
  const tab = action === 'preview' ? 'list' : action === 'diff' ? 'changes' : action
  const data = result?.view === view ? result.data : undefined
  const error = result?.view === view ? result.error : undefined
  const steps = toolsUsed(chat.items)
  useEffect(() => {
    setNotice('')
    if (action === 'steps') return
    if (action === 'changes' && !chat.bound) {
      setResult({view,data:{changes:[]}})
      return
    }
    let active = true
    const query = new URLSearchParams({agent,chat:chat.id,action,path,run:run || ''})
    api<Data>(`web-projects/${encodeURIComponent(project)}/workbench?${query}`)
      .then(data => {if (active) setResult({view,data})})
      .catch(() => {if (active) setResult({view,error:action === 'preview' ? '无法预览。仅支持 512 KiB 以内的 UTF-8 文本，可尝试下载。' : '读取失败，请检查授权或稍后重试。'})})
    return () => {active = false}
  }, [view,project,agent,chat.id,chat.bound,action,path,run])
  const save = () => download(path,agent,{id:project,chat:chat.id}).catch(() => setNotice('下载失败。请检查文件是否存在、已授权且不超过 20 MiB。'))
  return <div className="workbench">
    <div className="projectNav"><div className="row"><div className="seg">{tabs.map(([key,label]) => <button key={key} className={tab === key ? 'active' : ''} onClick={() => change({action:key,path:''})}>{label}</button>)}</div>
      <span className="grow"/>{action !== 'steps' && <button className="icon" title="刷新" onClick={() => change({...view})}><RefreshCw/></button>}</div>
    {path && <div className="row location"><button className="icon" title="返回" onClick={() => change(action === 'diff' ? {action:'changes',path:''} : {action:'list',path:path.split('/').slice(0,-1).join('/')})}><ArrowLeft/></button>
      <b className="cut grow" title={path}>{path}</b>{action === 'diff' && <button onClick={() => change({action:'preview',path})}>查看当前文件</button>}{action === 'preview' && <button className="icon" title="下载文件" onClick={save}><Download/></button>}</div>}
    </div>
    {notice && <p role="alert" className="negative">{notice}</p>}
    {error ? <p role="alert" className="muted">{error}</p> : !data && action !== 'steps' && <p className="muted">正在读取…</p>}
    {data?.items && <>
      <p className="muted">远程项目当前内容 · 只读浏览</p>
      {[...data.items].sort((first,second) => Number(second.directory)-Number(first.directory) || first.name.localeCompare(second.name)).map(item => <button key={item.name} className="option" onClick={() => change({action:item.directory ? 'list' : 'preview',path:path ? `${path}/${item.name}` : item.name})}>
        {item.directory ? <Folder className="rust"/> : <FileText/>}<span className="grow cut">{item.name}</span>{!item.directory && <small>{Math.ceil(item.size/1024)} KiB</small>}
      </button>)}
      {!data.items.length && <p className="muted">此目录没有可显示的文件。</p>}
      {data.truncated && <p className="muted">仅显示前 500 项。</p>}
    </>}
    {data?.text !== undefined && <TextPreview key={path} path={path} text={data.text}/>}
    {data?.changes && <>
      <p className="muted">本会话最近 50 个已结束任务的文件工具写入快照，不含 Shell 和外部修改。{chat.run && '当前任务结束后请刷新。'}</p>
      {data.changes.map(item => <button key={item.run + item.path} className="option" onClick={() => change({action:'diff',path:item.path,run:item.run})}>
        <FileText/><span className="grow cut">{item.path}<small>{new Date(item.time*1000).toLocaleString()}</small></span><small>{item.created ? '新增' : '修改'}</small>
      </button>)}
      {!data.changes.length && <p className="muted">暂无变更记录。</p>}
    </>}
    {data?.after !== undefined && <Diff before={data.before ?? null} after={data.after}/>}
    {action === 'steps' && <>
      <p className="muted">当前已加载历史中的工具调用 · {steps.length} 次</p>
      {steps.map((step,index) => <div key={index} className="row step"><Wrench/><span>{index+1}. {step}</span></div>)}
      {chat.run && <><p className="rust">{chat.run.stage}</p>{chat.run.steps.map((step,index) => <div key={index} className="step">{step}</div>)}</>}
    </>}
  </div>
}

function Diff({before,after}:{before:string|null;after:string}) {
  const lines = lineDiff(before,after)
  if (!lines) return <><p className="muted">变更较大，分开展示两个版本。</p><h3>修改前</h3><pre>{before}</pre><h3>修改后</h3><pre>{after}</pre></>
  return <><p className="row"><span className="good">+{lines.filter(line => line.startsWith('+')).length}</span><span className="negative">−{lines.filter(line => line.startsWith('-')).length}</span><small>本轮写入快照</small></p>
    <pre>{lines.map((line,index) => <span key={index} className={line.startsWith('+') ? 'added' : line.startsWith('-') ? 'removed' : ''}>{line}{'\n'}</span>)}</pre></>
}
