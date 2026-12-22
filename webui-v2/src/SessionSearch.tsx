import {useEffect, useState} from 'react'
import {FolderOpen, MessageSquare} from 'lucide-react'
import {api} from './api'
import type {Chat, Workspace} from './workspace'

type Batch = {matches:{chat:string;text:string}[];skipped:number}

export function SessionSearch({workspace,sessions,select}:{workspace:Workspace;sessions:Chat[];select:(chat:Chat,term?:string)=>void}) {
  const [query,setQuery] = useState('')
  const [limit,setLimit] = useState(40)
  const [result,setResult] = useState<{term:string;ids:string;hits:Map<string,string>;skipped:number;done:boolean}>()
  const term = query.trim().toLowerCase()
  const ids = JSON.stringify(sessions.filter(chat => chat.entry).map(chat => chat.id))
  useEffect(() => {
    setResult(undefined)
    if (!term) return
    const controller = new AbortController()
    const {signal} = controller
    const timer = setTimeout(async () => {
      const chats:string[] = JSON.parse(ids)
      const hits = new Map<string,string>()
      let skipped = 0
      for (let offset=0; offset<chats.length; offset+=20) {
        const timeout = setTimeout(() => controller.abort('timeout'),30000)
        try {
          const batch = await api<Batch>('web-sessions/search','POST',{agent:workspace.agent,query:term,chats:chats.slice(offset,offset+20)},signal)
          if (signal.aborted) return
          for (const match of batch.matches) hits.set(match.chat,match.text)
          skipped += batch.skipped
        } catch { skipped += chats.length-offset; break }
        finally { clearTimeout(timeout) }
        if (offset+20 < chats.length) setResult({term,ids,hits:new Map(hits),skipped,done:false})
      }
      if (!signal.aborted || signal.reason === 'timeout') setResult({term,ids,hits,skipped,done:true})
    },350)
    return () => {controller.abort(); clearTimeout(timer)}
  },[term,ids,workspace.agent])
  const current = term && result?.term === term && result.ids === ids ? result : undefined
  const rows = term ? sessions.filter(chat => chat.title.toLowerCase().includes(term) || current?.hits.has(chat.id)) : sessions
  return <>
    <input className="field" type="search" autoFocus maxLength={128} placeholder="搜索标题和消息正文" value={query} onChange={event => {setQuery(event.target.value); setLimit(40)}}/>
    <div className="muted" role="status">{term && !current?.done ? '正在搜索历史消息…' : `${rows.length} 个会话 · 含已归档`}
      {!!current?.skipped && ` · ${current.skipped} 个会话正文未能检索`}</div>
    {rows.slice(0,limit).map(chat => {
      const snippet = current?.hits.get(chat.id)
      return <button className="option searchHit" key={chat.id} onClick={() => select(chat,snippet ? term : undefined)}>
        {chat.project ? <FolderOpen/> : <MessageSquare/>}
        <span className="grow"><b className="cut">{chat.title}</b>
          <small>{workspace.flags.get(chat.id) === 'archived' && '已归档 · '}{chat.project ? workspace.projectName(chat) || '未授权项目' : '普通会话'}</small>
          {snippet && <span className="snippet">{snippet}</span>}
        </span>
      </button>
    })}
    {rows.length > limit && <button className="option" onClick={() => setLimit(value => value+40)}>显示更多（剩余 {rows.length-limit} 个）</button>}
  </>
}
