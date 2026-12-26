import {useState} from 'react'
import {Activity, CheckCircle2, CircleAlert, CircleStop, LoaderCircle, ShieldCheck} from 'lucide-react'
import {statusLabel, type Receipt} from './activity'
import type {Chat, Workspace} from './workspace'

const icons = {waiting:ShieldCheck, accepted:LoaderCircle, completed:CheckCircle2, failed:CircleAlert, cancelled:CircleStop, interrupted:CircleAlert}
const taskLabels:Record<string,string> = {queued:'排队中',running:'执行中',completed:'已完成',failed:'失败',cancelled:'已取消'}

export function ActivityPanel({workspace,select,groups,unread}:{workspace:Workspace; select:(chat:Chat)=>void; groups:Workspace['groups']; unread:Set<string>}) {
  const [problem,setProblem] = useState('')
  const [preparing,setPreparing] = useState(false)
  const [limit,setLimit] = useState(12)
  const {waiting,running,ended} = groups
  async function retry(item:Receipt) {
    setPreparing(true)
    setProblem('')
    try { select(await workspace.prepareRetry(item)) }
    catch (error) { setProblem(error instanceof Error ? error.message : '无法恢复指令') }
    finally { setPreparing(false) }
  }
  function row(item:Receipt) {
    const chat = workspace.chats.get(item.chat)
    const live = chat?.run && (chat.run.ticket?.web_run || 'legacy:'+item.chat) === item.id
    const waiting = item.status === 'waiting'
    const active = waiting || item.status === 'accepted'
    const retryable = !active && item.status !== 'completed' && !!workspace.watch(item.id)
    const Icon = icons[item.status]
    const label = statusLabel[item.status]
    const date = new Date(item.created*1000).toLocaleString('zh-CN',{month:'numeric',day:'numeric',hour:'2-digit',minute:'2-digit',second:'2-digit'})
    return <div key={item.id} className="row receipt">
      <button className="option grow" disabled={!chat} onClick={() => {
        if (!chat) return
        if (!active) workspace.markRead(item.id)
        select(chat)
      }}>
        <Icon className={waiting ? 'rust' : active ? 'busy' : item.status === 'completed' ? 'good' : item.status === 'cancelled' ? 'muted' : 'negative'}/>
        <span className="grow cut">{unread.has(item.id) && <i className="unread" aria-label="未读"/>}{chat?.title || '会话不可用'}
          <small>{label} · {date} 提交</small>
          {chat?.project && <small>{workspace.projectName(chat) || '未授权项目'}</small>}
          {active && <small>{live ? chat?.run?.stage !== label && chat?.run?.stage : chat?.remote?.stage || (workspace.health?.conversation_watch ? '打开会话查看进度' : item.id.startsWith('desktop:') ? '请在 Desktop 中处理' : '请在发起任务的浏览器中处理')}</small>}
        </span>
      </button>
      {retryable && <button className="outline" disabled={preparing || !chat || !!chat.run} onClick={() => void retry(item)}>准备重试</button>}
    </div>
  }
  return <div className="activityPanel">
    {workspace.activityError && <p className="negative">{workspace.activityError}<button onClick={() => workspace.refreshActivity()}>刷新</button></p>}
    {problem && <p role="alert" className="negative">{problem}</p>}
    {waiting.length > 0 && <><div className="section rust">待授权 · {waiting.length}</div>{waiting.map(row)}</>}
    <div className="section">执行中 · {running.length}</div>
    {running.length ? running.map(row) : <p className="muted">暂无执行中的对话任务</p>}
    {workspace.tasks.length > 0 && <><div className="section">后台任务</div>
      {workspace.tasks.map(task => <button className="option" key={task.id} disabled={!workspace.chats.has(task.origin_chat_id)} onClick={() => select(workspace.chats.get(task.origin_chat_id)!)}>
        <Activity/><span>{task.label}<small>{taskLabels[task.status.toLowerCase()] || task.status} {task.progress}</small></span></button>)}</>}
    {workspace.supportsActivity && <>
      <div className="section row"><span className="grow">最近结束 · {ended.length}</span>{unread.size > 0 && <button className="rust" onClick={() => workspace.markRead(...unread)}>全部已读</button>}</div>
      {!ended.length && <p className="muted">暂无已结束的任务</p>}
      {ended.slice(0,limit).map(row)}
      {ended.length > limit && <button onClick={() => setLimit(limit+12)}>显示更多</button>}
    </>}
  </div>
}
