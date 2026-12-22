import {useEffect, useMemo, useState} from 'react'
import {ArrowLeft, Code2, Copy, Download, FileText, FolderOpen, Globe, RefreshCw} from 'lucide-react'
import {download, preview, saveBlob} from './api'
import {collectOutputs, isHtml, previewLimit, type Output} from './outputs'
import {history} from './session'
import type {Chat} from './workspace'

function staticPage(text:string) {
  const template = document.createElement('template')
  template.innerHTML = text
  template.content.querySelectorAll('script,meta,link,base,iframe,frame,object,embed,portal,template,svg,math,noscript').forEach(node => node.remove())
  for (const node of template.content.querySelectorAll('*')) {
    for (const name of node.getAttributeNames()) {
      if (/^(on|href$|action$|formaction$|ping$|target$|autofocus$|srcset$|poster$|background$)/i.test(name)) node.removeAttribute(name)
    }
    if (node.hasAttribute('src') && !(node.tagName === 'IMG' && /^data:image\/(png|jpeg|gif|webp);base64,/i.test(node.getAttribute('src')!))) node.removeAttribute('src')
  }
  return `<!doctype html><meta charset="utf-8"><meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; img-src data:; base-uri 'none'; form-action 'none'"><meta name="viewport" content="width=device-width,initial-scale=1">${template.innerHTML}`
}

export function TextPreview({path,text}:{path:string;text:string}) {
  const [render,setRender] = useState(isHtml(path))
  const [copy,setCopy] = useState('复制')
  const [wrap,setWrap] = useState(true)
  const page = useMemo(() => render ? staticPage(text) : '',[render,text])
  return <div className="textPreview">
    <div className="row outputTools">
      {isHtml(path) && <div className="seg">{['预览','源码'].map((label,index) => <button key={label} className={render === !index ? 'active' : ''} aria-pressed={render === !index} onClick={() => setRender(!index)}>{label}</button>)}</div>}
      <span className="grow"/>
      {!render && <button aria-pressed={wrap} className={wrap ? 'rust' : ''} onClick={() => setWrap(!wrap)}>自动换行</button>}
      <button onClick={async () => {
        try { await navigator.clipboard.writeText(text); setCopy('已复制') }
        catch { setCopy('请手动复制'); setRender(false) }
      }}><Copy/>{copy}</button>
    </div>
    {render ? <><small>静态预览 · 不运行脚本，不加载外部资源</small>
      <iframe title="HTML 静态预览" sandbox="" referrerPolicy="no-referrer" srcDoc={page}/></> :
      <pre className={wrap ? 'wrapText' : ''}>{text || '（空文件）'}</pre>}
  </div>
}

export function OutputPanel({chat,agent,initial,canBrowse,openProject}:{chat:Chat;agent:string;initial:string;canBrowse:boolean;openProject:()=>void}) {
  const [selected,select] = useState<Output|undefined>(() => initial ? {path:initial} : undefined)
  const [query,search] = useState('')
  const [notice,setNotice] = useState('')
  const [saving,setSaving] = useState(false)
  const entries = collectOutputs(history(chat.items))
  const visible = entries.filter(entry => entry.path.toLowerCase().includes(query.trim().toLowerCase()))
  const project = chat.project ? {id:chat.project,chat:chat.id} : undefined
  const blocked = !!project && !canBrowse

  async function save(entry:Output) {
    setNotice('')
    setSaving(true)
    try {
      if (entry.text !== undefined) saveBlob(entry.path,new Blob([entry.text],{type:'text/plain;charset=utf-8'}))
      else if (!blocked) await download(entry.path,agent,project)
    } catch { setNotice('下载失败，请检查文件是否存在、大小和访问权限。') }
    finally { setSaving(false) }
  }
  const saveButton = (entry:Output) => <button className="icon" title="下载文件" disabled={saving || (entry.text === undefined && blocked)} onClick={() => save(entry)}><Download/></button>
  return <div className="workbench outputs">
    {notice && <p role="alert" className="negative">{notice}</p>}
    {blocked && <p className="muted">{chat.bound ? '项目文件暂不可用，请在电脑端检查共享设置。' : '发送第一条消息后即可浏览项目文件。'}</p>}
    {selected ? <>
      <div className="row projectNav"><button className="icon" title="返回产出列表" onClick={() => {select(undefined);setNotice('')}}><ArrowLeft/></button>
        <b className="grow cut" title={selected.path}>{selected.path.split('/').pop()}</b>{saveButton(selected)}</div>
      {selected.text !== undefined ? new Blob([selected.text]).size > previewLimit ? <p>代码片段超过 512 KiB，请下载查看。</p> : <TextPreview path={selected.path} text={selected.text}/> :
        !blocked && <RemotePreview key={selected.path} path={selected.path} agent={agent} project={project?.id} chat={chat.id}/>}
    </> : <>
      {canBrowse && <button className="option" onClick={openProject}><FolderOpen className="rust"/><span>项目工作台<small>文件下载、代码变更和执行过程</small></span></button>}
      <p className="muted">{entries.length ? `已加载消息中的附件与代码片段 · ${entries.length} 项` : '已加载的消息中暂无附件或代码片段。'}{chat.start > 0 && ' 可返回会话加载更早消息。'}</p>
      {entries.length > 5 && <input className="field" placeholder="搜索文件名或路径" value={query} onChange={event => search(event.target.value)}/>}
      {!visible.length && !!entries.length && <p className="muted">没有匹配的产出</p>}
      {visible.map(entry => <div key={(entry.text === undefined ? 'file:' : 'code:')+entry.path} className="row outputEntry">
        <button className="option grow" disabled={blocked && entry.text === undefined} onClick={() => {select(entry);setNotice('')}}>
          {isHtml(entry.path) ? <Globe className="rust"/> : entry.text !== undefined ? <Code2/> : <FileText/>}
          <span className="grow cut" title={entry.path}>{entry.path.split('/').pop()}<small className="cut">{entry.text !== undefined ? '回复中的代码片段' : entry.path.includes('/') ? entry.path : '会话附件'}</small></span>
        </button>{saveButton(entry)}
      </div>)}
    </>}
  </div>
}

function RemotePreview({path,agent,project,chat}:{path:string;agent:string;project?:string;chat:string}) {
  const [text,setText] = useState<string|null>()
  const [revision,reload] = useState(0)
  useEffect(() => {
    const controller = new AbortController()
    const timer = setTimeout(() => controller.abort(),30000)
    let active = true
    setText(undefined)
    preview(path,agent,project ? {id:project,chat} : undefined,controller.signal)
      .then(value => {if (active) setText(value)})
      .catch(() => {if (active) setText(null)})
      .finally(() => clearTimeout(timer))
    return () => {active = false; clearTimeout(timer); controller.abort()}
  },[path,agent,project,chat,revision])
  if (text === undefined) return <p className="muted">正在读取…</p>
  if (text === null) return <p className="muted">无法读取或预览该文件。仅支持 512 KiB 以内的 UTF-8 文本，可尝试下载。<button onClick={() => reload(revision+1)}><RefreshCw/>重试</button></p>
  return <TextPreview path={path} text={text}/>
}
