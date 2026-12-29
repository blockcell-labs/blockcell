import { memo, useCallback, useEffect, useLayoutEffect, useMemo, useReducer, useRef, useState, type ReactNode } from 'react'
import { createRoot } from 'react-dom/client'
import {CardActions, CopyButton, Reply, Steps} from './Reply'
import {
  Activity, Archive, ArrowDown, ArrowUp, Bot, Check, ChevronDown, Ellipsis, FileText, FolderOpen, LoaderCircle, Pin, Trash2,
  Maximize2, MessageSquare, PanelLeft, Paperclip, RotateCcw, Search, Settings2, ShieldCheck, Square, SquarePen, X,
} from 'lucide-react'
import { authenticated, base, login, loginCaptcha, prefix, type Captcha } from './api'
import {OutputPanel} from './OutputPanel'
import {SessionSearch} from './SessionSearch'
import {groupSessions,latestMatch,projectSessions,type Flag} from './library'
import {followViewport,swipeClosed} from './mobile'
import {memberSummary, runLabel, teamSummary} from '../../desktop/src/lib/web-run-state.ts'
import { approvalText, history, regeneration } from './session'
import { Workspace, Chat, type Draft } from './workspace'
import { Choices, Device, Settings, usePreferences } from './Settings'
import { canSend, connectionType } from './preferences'
import { ProjectPanel } from './ProjectPanel'
import { ActivityPanel } from './ActivityPanel'
import { AppAccess, useTaskAlerts } from './AppAccess'
import './style.css'

function Mark() {
  return <svg className="mark" viewBox="0 0 32 32" aria-hidden="true" style={{stroke:'none'}}>
    <rect width="32" height="32" rx="9" fill="#242724" />
    {Array.from({length:9}, (_, index) => <rect key={index} x={6 + index % 3 * 7} y={6 + Math.floor(index / 3) * 7}
      width="5.6" height="5.6" rx="1.5" fill={index === 4 ? '#75deb2' : [1,8].includes(index) ? '#ff843d' : '#dadfd9'} />)}
  </svg>
}

function Login({done}: {done:()=>void}) {
  const [busy, setBusy] = useState(true)
  const [error, setError] = useState('')
  const [captcha, setCaptcha] = useState<Captcha | null>(null)
  const loadCaptcha = useCallback(async (refresh?: string) => {
    setBusy(true)
    try { setCaptcha(await loginCaptcha(refresh)); setError('') }
    catch (reason) { setError(reason instanceof Error ? reason.message : String(reason)) }
    finally { setBusy(false) }
  }, [])
  useEffect(() => { void loadCaptcha() }, [loadCaptcha])
  return <div className="login"><form onSubmit={async event => {
    event.preventDefault()
    if (busy) return
    const fields = new FormData(event.currentTarget)
    setBusy(true)
    try {
      const failure = await login(String(fields.get('password')), captcha?.id, captcha ? String(fields.get('captcha')) : undefined)
      if (!failure) return done()
      setCaptcha(failure.captcha ?? null)
      setError(failure.message)
    } catch (reason) { setError(reason instanceof TypeError ? '无法连接，请检查网络和访问地址' : reason instanceof Error ? reason.message : String(reason)) }
    finally { setBusy(false) }
  }}>
    <div className="brand row"><Mark/>BlockCell</div>
    <h2>登录远程工作台</h2><p className="muted">{new URL(base).host}</p>
    {(connectionType(base) === 'plain' || connectionType(location.origin) === 'plain') && <p className="negative">远程 HTTP 连接未加密，建议改用 HTTPS 后再输入密码。</p>}
    <input className="field" name="password" type="password" aria-label="登录密码" autoComplete="current-password" placeholder="输入登录密码" required autoFocus />
    {captcha && <div className="row captcha">
      <input key={captcha.id} className="field grow" name="captcha" inputMode="numeric" autoComplete="off" pattern="[0-9]{5}" maxLength={5} aria-label="图形验证码" placeholder="5 位验证码" required />
      <button type="button" title="换一张验证码" aria-label="换一张验证码" disabled={busy} onClick={() => void loadCaptcha(captcha.id)}>
        <img src={captcha.image} width="120" height="40" alt="请输入图中的五位数字"/>
      </button>
    </div>}
    {captcha && <p className="muted">验证码 2 分钟内有效，点击图片可换一张。</p>}
    {error && <p role="alert" className="negative">{error}</p>}
    <button className="primary" disabled={busy}>{busy ? '正在连接…' : '登录'}</button>
  </form></div>
}

function Dialog({title, close, children}: {title:string; close:()=>void; children:ReactNode}) {
  const ref = useRef<HTMLDialogElement>(null)
  useEffect(() => {
    ref.current?.showModal()
    ref.current?.querySelector<HTMLTextAreaElement>('.draftEditor')?.focus({preventScroll:true})
  }, [])
  return <dialog ref={ref} aria-label={title} className={title === '编辑草稿' ? 'drawer draftDrawer' : title === '工作动态' ? 'drawer' : title === '项目工作台' || title === '会话产出' ? 'drawer projectDrawer' : ''} onCancel={close}
    onClick={event => {if (event.target === event.currentTarget) close()}}>
    <div className="row dialogTitle"><h2 className="grow">{title}</h2><button className="icon" title="关闭" onClick={close}><X/></button></div>
    <div id="content">{children}</div>
  </dialog>
}

type MessageActions = {openFile:(path:string)=>void; prepare:(text:string)=>void}

const HistoryRows = memo(function HistoryRows({messages,prompt,prepare,openFile,status}: MessageActions & {messages:ReturnType<typeof history>;prompt?:string;status?:string}) {
  return <>{messages.map((message, index) => <div key={index} className="message">
      {message.role === 'user' ? <><div className="user">{message.content}</div>
        {message.content && <div className="userCopy"><CopyButton text={message.content} label="复制问题"/></div>}</> : <>
        <div className="author row"><Mark/><b>BlockCell</b></div>
        <div className="answer"><Steps steps={message.steps}/><Reply text={message.content} latest={index === messages.length-1}/>
          {message.outcome === 'incomplete' && <small>{runLabel(index === messages.length-1 ? status : undefined)}</small>}
          <div className="row messageActions">
            {message.content && <CopyButton text={message.content} label="复制回复"/>}
            {prompt && index === messages.length-1 && <button title="将原问题放回输入框，确认后再发送" onClick={() => prepare(prompt)}><RotateCcw/>重新生成</button>}
          </div>
        </div></>}
      {message.media?.map(path => <button key={path} className="outline attachment" onClick={() => openFile(path)}><FileText/>{path.split('/').pop()}</button>)}
    </div>)}</>
})

function Thread({workspace, openFile, prepare, locate}: MessageActions & {workspace:Workspace; locate?:{term:string}}) {
  const chat = workspace.current, run = chat.displayRun
  const stream = useRef<HTMLDivElement>(null)
  const pinned = useRef(true)
  const viewport = useRef({width:0,height:0})
  const [away,setAway] = useState(false)
  const waiting = !!run?.approvals.length
  useLayoutEffect(() => {
    const node = stream.current!
    const resize = new ResizeObserver(() => {
      viewport.current = {width:node.clientWidth,height:node.clientHeight}
      if (pinned.current) node.scrollTop = node.scrollHeight
    })
    resize.observe(node)
    resize.observe(node.querySelector('#thread')!)
    return () => resize.disconnect()
  }, [])
  const previousHeight = useRef(0)
  useLayoutEffect(() => {
    const node = stream.current
    if (!node) return
    if (previousHeight.current && !chat.loading) {
      node.scrollTop += node.scrollHeight - previousHeight.current
      previousHeight.current = 0
    } else if (pinned.current) node.scrollTop = node.scrollHeight
  }, [chat.items, chat.total, chat.loading, run?.answer, run?.stage, run?.approvals.length, chat.error])
  const rows = useMemo(() => history(chat.items),[chat.items])
  const prompt = run || chat.loading || chat.uploading || chat.error || chat.result ? undefined : regeneration(rows)
  const hideIncomplete = !!(run || chat.result)
  const messages = useMemo(() => hideIncomplete && rows.at(-1)?.outcome === 'incomplete' ? rows.slice(0,-1) : rows,[rows,hideIncomplete])
  const located = useRef<typeof locate>()
  const matchIndex = locate && located.current !== locate ? latestMatch(messages,locate.term) : -1
  useLayoutEffect(() => {
    if (!locate || located.current === locate || chat.loading) return
    if (matchIndex < 0 && chat.start > 0 && !run && !chat.error) {
      void workspace.load(chat,true,true)
      return
    }
    located.current = locate
    const node = stream.current!
    const match = node.querySelectorAll<HTMLElement>('.message')[matchIndex]
    if (!match) return
    match.scrollIntoView({block:'center'})
    match.animate([{background:'var(--wash)'},{background:'transparent'}],{duration:2800})
    pinned.current = node.scrollHeight - node.clientHeight - node.scrollTop < 70
    setAway(!pinned.current)
  },[locate,matchIndex,chat,chat.start,chat.loading,chat.error,run,workspace])
  return <div className="timeline"><div id="stream" ref={stream} onScroll={event => {
    const node = event.currentTarget
    if (pinned.current && (node.clientHeight !== viewport.current.height || node.clientWidth !== viewport.current.width)) return
    pinned.current = node.scrollHeight - node.clientHeight - node.scrollTop < 70
    setAway(!pinned.current)
  }}><div id="thread" className="column">
    {chat.start > 0 && !run && <button className="earlier muted" disabled={chat.loading} onClick={() => {
      previousHeight.current = stream.current!.scrollHeight
      void workspace.load(chat,true,true)
    }}>{chat.loading ? '正在读取…' : '加载更早消息'}</button>}
    {!messages.length && !run && !chat.error && !chat.result && (chat.loading || !workspace.ready ?
      <div className="welcome"><LoaderCircle className="busy" aria-label="正在同步会话"/></div> :
      <div className="welcome"><Mark/><h1>{chat.project ? '从项目的哪一步开始？' : '今天想完成什么？'}</h1><p className="muted">{chat.project ? '智能体将在远程项目目录中工作，可直接引用项目内的文件。' : '给智能体交代任务，稍后可在最近会话查看结果。'}</p></div>)}
    <HistoryRows messages={messages} prompt={prompt} openFile={openFile} prepare={prepare} status={workspace.receipts.find(item => item.chat === chat.id)?.status}/>
    {run && <div className="message">
      {run.question && !(chat.remote && messages.at(-1)?.role === 'user' && messages.at(-1)?.content === run.question) && <div className="user">{run.question}</div>}
      <div className="author row"><Mark/><b>BlockCell</b><span className="muted row"><LoaderCircle className="busy"/>{run.stage}</span></div>
      <div className="answer">
        <Steps steps={run.steps}/>
        {!!run.plan?.length && <details className="toolSteps">
          <summary>主 Agent 计划 · {run.plan.filter(step => step.status === 'completed').length}/{run.plan.length} 已完成</summary>
          <ol>{run.plan.map(step => <li key={step.n}>{step.desc} · {step.title}</li>)}</ol>
        </details>}
        {run.coding_team && <details className="muted" open={run.coding_team.stage === 'incomplete'}>
          <summary>{teamSummary(run.coding_team)}</summary>
          {run.coding_team.members.map(member => <div key={member.name}>{memberSummary(member)}</div>)}
        </details>}
        {run.resolution && run.stage !== run.resolution && <small className="muted">{run.resolution}</small>}
        {run.answer && !run.detached && <div className="streaming"><Reply text={run.answer} streaming/></div>}
        {run.detached && !run.ticket && <div className="muted">正在从会话历史核对结果。停止跟踪不会取消服务端任务。<button onClick={() => workspace.untrack()}>停止跟踪</button></div>}
        {run.ticket && workspace.online && !workspace.supportsRuns && <div className="muted">当前版本仅支持查看历史记录，请更新 BlockCell 后再管理任务。</div>}
        {run.approvals.map(request => <div className="approval" key={request.request_id}>
          <h3 className="row rust"><ShieldCheck/>请求使用 {request.tool_name}</h3>
          <pre>{approvalText(request.description, request.paths)}</pre>
          <small>{chat.remote ? '仅授权本次操作，处理结果会同步到发起设备。' : run.ticket ? '仅授权本次操作。可在同一浏览器重新登录处理，超时后自动失效。' : '仅限本次操作。离开页面可能使授权失效。'}</small>
          <div className="row"><button className="outline" onClick={() => workspace.approve(request,false)}>拒绝</button>
            <button className="primary" onClick={() => workspace.approve(request,true)}>允许本次</button></div>
        </div>)}
      </div>
    </div>}
    {chat.result && <p role="status" className="muted">{chat.result}</p>}
    {chat.error && <div role="alert" className="negative">{chat.error}{chat.entry && <button onClick={() => workspace.load(chat,true)}>重新读取</button>}</div>}
  </div></div>
    {away && <button className="jump" aria-label={waiting ? '查看待授权操作' : '回到最新消息'} onClick={() => {
      const node = stream.current!
      const approval = node.querySelector('.approval')
      if (approval) approval.scrollIntoView({block:'end'})
      else node.scrollTop = node.scrollHeight
    }}>{waiting ? <ShieldCheck/> : <ArrowDown/>}<span className="cut">{waiting ? '查看待授权操作' : run?.stage || '回到最新消息'}</span></button>}
  </div>
}

function Workbench({agent, drafts, preferences, changeAgent}:{agent:string; drafts?:Draft[]; preferences:ReturnType<typeof usePreferences>; changeAgent:(value:string,drafts:Draft[])=>void}) {
  const [, update] = useReducer(value => value + 1, 0)
  const [workspace] = useState(() => new Workspace(agent, update, drafts))
  const [dialog, show] = useState('')
  const [notice, setNotice] = useState('')
  const [locate,setLocate] = useState<{term:string}>()
  const [removeError,setRemoveError] = useState('')
  const [target,setTarget] = useState<{chat:Chat;updated?:string}>()
  const [folder, setFolder] = useState('')
  const [nav, setNav] = useState('')
  const swipe = useRef<{left:number;top:number}>()
  const main = useRef<HTMLElement>(null)
  const sidebar = useRef<HTMLElement>(null)
  const {large,modifier} = preferences
  const route = workspace.route
  const touch = matchMedia('(pointer:coarse)').matches
  const input = useRef<HTMLTextAreaElement>(null)
  const editor = useRef<HTMLTextAreaElement>(null)
  const selection = useRef<{start:number;end:number}>()
  useLayoutEffect(() => {
    const range = selection.current
    if (!range) return
    const field = dialog === '编辑草稿' ? editor.current : input.current
    field?.setSelectionRange(range.start,range.end)
    if (dialog !== '编辑草稿') selection.current = undefined
  },[dialog])
  const upload = useRef<HTMLInputElement>(null)
  const chat = workspace.current
  const cardActions = useMemo(() => ({
    append(text:string) {
      if (chat.uploading || chat.removing) return setNotice('会话正在处理，请稍后再填入。')
      chat.draft = chat.draft ? `${chat.draft}\n${text}` : text
      update()
      input.current?.focus()
    },
    focus(value?:Chat['chartFocus']) { if (!chat.run) chat.chartFocus = value },
  }),[chat])
  const sessions = [...workspace.chats.values()].filter(item => item.entry || item.run || item.remoteStarted || item.name || item.draft || item.error || item.queue.length)
    .sort((first, second) => second.time-first.time)
  const groups = workspace.groups
  useTaskAlerts(workspace,groups,show)
  const unread = new Set(groups.ended.filter(item => {
    const watch = workspace.watch(item.id)
    return watch && !watch.read
  }).map(item => item.id))
  const attention = groups.waiting.length + unread.size
  const pendingElsewhere = groups.waiting.filter(item => item.chat !== chat.id || !chat.displayRun?.approvals.length).length
  const unreadChats = new Set(groups.ended.filter(item => unread.has(item.id)).map(item => item.chat))
  const archived = sessions.filter(item => workspace.flags.get(item.id) === 'archived')
  const active = sessions.filter(item => workspace.flags.get(item.id) !== 'archived')
  const ordinary = groupSessions(active.filter(item => !item.project),workspace.flags)
  const recent = projectSessions(active)
  const flag = workspace.flags.get(chat.id)
  const running = !!chat.run || !!chat.remote || [...groups.waiting,...groups.running].some(item => item.chat === chat.id)
  const queuing = running || !!chat.queue.length
  const projectName = (id:string) => workspace.projects.find(item => item.id === id)?.name || '未授权项目'
  const unavailable = !!chat.project && workspace.online && !workspace.projectName(chat)
  const canBrowse = workspace.supportsWorkbench && (chat.bound || workspace.browseBeforeSend) && !!workspace.projectName(chat)
  function openProject(id:string) {
    setFolder(id)
    show('项目会话')
  }
  function useProject(id:string, bind = false) {
    const target = bind && (!chat.bound || chat.project === id) ? chat : new Chat()
    target.project = id
    select(target)
    input.current?.focus()
  }
  const [initialFile,setInitialFile] = useState('')
  useEffect(() => {
    if (workspace.supportsProjects && (dialog === '项目' || dialog === '选择项目' || dialog === '项目工作台' || dialog === '会话产出')) {
      void workspace.refreshProjects().catch(() => {})
    }
  }, [dialog, workspace])
  const close = () => show('')
  function organize(value?:Flag) {
    try { workspace.flag(chat,value) }
    catch { setNotice('无法保存会话偏好，请检查浏览器存储。'); close(); return }
    if (value === 'archived') select()
    else close()
  }
  function select(item?: Chat, term?:string) {
    setLocate(term ? {term} : undefined)
    if (item) workspace.markRead(...groups.ended.filter(record => record.chat === item.id && unread.has(record.id)).map(record => record.id))
    workspace.select(item)
    setNav(previous => previous === 'navOpen' ? '' : previous)
    close()
  }
  function toggleNav() {
    setNav(previous => matchMedia('(max-width:800px)').matches ? previous === 'navOpen' ? '' : 'navOpen' : previous === 'collapsed' ? '' : 'collapsed')
  }
  useLayoutEffect(() => {
    const screen = matchMedia('(max-width:800px)')
    const reset = () => setNav('')
    screen.addEventListener('change',reset)
    return () => screen.removeEventListener('change',reset)
  },[])
  useLayoutEffect(() => {
    const panel = main.current!
    panel.inert = nav === 'navOpen'
    if (nav === 'navOpen') sidebar.current?.querySelector('button')?.focus({preventScroll:true})
    return () => { panel.inert = false }
  },[nav])
  useEffect(() => {
    workspace.start()
    function keys(event: KeyboardEvent) {
      if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === 'k') {
        event.preventDefault(); show('搜索会话')
      }
      if (event.key === 'Escape') setNav(previous => previous === 'navOpen' ? '' : previous)
    }
    document.addEventListener('keydown', keys)
    return () => {workspace.dispose(); document.removeEventListener('keydown', keys)}
  }, [workspace])
  useEffect(() => {
    if (dialog !== '工作动态') return
    let active = true, busy = false
    let timer:number | undefined
    const refresh = async () => {
      clearTimeout(timer)
      if (busy || document.hidden || !navigator.onLine) return
      busy = true
      try { await workspace.activity() }
      catch (reason) { if (active) setNotice(String(reason)) }
      finally {
        busy = false
        if (active && !document.hidden) timer = window.setTimeout(refresh,8000)
      }
    }
    void refresh()
    document.addEventListener('visibilitychange',refresh)
    window.addEventListener('online',refresh)
    return () => {
      active = false
      clearTimeout(timer)
      document.removeEventListener('visibilitychange',refresh)
      window.removeEventListener('online',refresh)
    }
  }, [dialog, workspace])
  useEffect(() => {
    if (!notice) return
    const timer = setTimeout(() => setNotice(''), 6000)
    return () => clearTimeout(timer)
  }, [notice])
  useLayoutEffect(() => {
    const node = input.current!
    node.style.height = ''
    if (node.scrollHeight > node.clientHeight) node.style.height = `${node.scrollHeight}px`
  }, [chat.draft,chat.id])
  const openFile = useCallback((path = '') => {
    setInitialFile(path)
    show('会话产出')
  },[])
  const prepare = useCallback((text:string) => {
    if (chat.draft || chat.files.length) return setNotice('输入框已有草稿或附件，请先处理。')
    chat.draft = text
    setNotice('已回填原问题。再次发送可能重复执行工具，请核对后发送。')
    update()
    input.current?.focus()
  },[chat])
  const row = (item:Chat) => <button key={item.id} className={`option ${item === chat ? 'active' : ''}`} onClick={() => select(item)}>
    {workspace.flags.get(item.id) === 'pinned' ? <Pin/> : <MessageSquare/>}<span className="grow cut">{item.title}</span>
    {unreadChats.has(item.id) && <i className="newResult" aria-label="有新结果"/>}
    {item.run && (item.run.approvals.length ? <ShieldCheck className="rust"/> : <LoaderCircle className="busy"/>)}
  </button>
  return <div id="shell" className={nav + (large ? ' large' : '')}>
    <div id="veil" onClick={() => setNav('')}/>
    <aside ref={sidebar} id="navigation" onTouchStart={event => {
      const point = event.touches[0]
      swipe.current = nav === 'navOpen' && event.touches.length === 1 ? {left:point.clientX,top:point.clientY} : undefined
    }} onTouchCancel={() => {swipe.current = undefined}} onTouchEnd={event => {
      const start = swipe.current
      swipe.current = undefined
      const point = event.changedTouches[0]
      if (start && point && !event.touches.length && swipeClosed(point.clientX-start.left,point.clientY-start.top)) setNav('')
    }}>
      <div className="row brand"><Mark/>BlockCell<button className="icon" title="收起侧栏" onClick={toggleNav}><PanelLeft/></button></div>
      <nav>
        <button className="primary" onClick={() => select()}><span className="row"><SquarePen/>新建会话</span></button>
        <button onClick={() => show('搜索会话')}><Search/>搜索会话<kbd>⌘ K</kbd></button>
        {workspace.supportsProjects && <button onClick={() => show('项目')}><FolderOpen/>项目</button>}
        <button onClick={() => show('工作动态')}><Activity/>工作动态{attention > 0 ? <span className="count">{attention}</span> : groups.running.length > 0 && <small className="runningCount">{groups.running.length} 执行中</small>}</button>
      </nav>
      <div className="recent">{ordinary.map(([label,items]) => <div key={label}><div className="group">{label}</div>{items.map(row)}</div>)}{workspace.ready && !ordinary.length && <div className="group">暂无普通会话</div>}
        {recent.size > 0 && <><div className="group">最近项目</div>{[...recent].map(([id,items]) => {
          return <button key={id} className={chat.project === id ? 'active' : ''} onClick={() => openProject(id)}>
            <FolderOpen/><span className="grow cut">{projectName(id)}</span>{items.some(item => unreadChats.has(item.id)) && <i className="newResult" aria-label="有新结果"/>}{items.some(item => item.run?.approvals.length) ? <ShieldCheck className="rust"/> : items.some(item => item.run) ? <LoaderCircle className="busy"/> : <small>{items.length}</small>}
          </button>
        })}</>}
        {archived.length > 0 && <button className="archiveLink" onClick={() => show('已归档')}><Archive/>已归档<span className="grow"/><small>{archived.length}</small></button>}
      </div>
      <div className="profile row"><span className="avatar"><Bot/></span><div className="grow cut">{workspace.agentName}<small>当前智能体</small></div><button className="icon" title="设置" onClick={() => show('设置')}><Settings2/></button></div>
    </aside>
    <main ref={main}>
      <header className="row"><button id="openNav" className="icon" title="展开侧栏" aria-controls="navigation" aria-expanded={nav === 'navOpen'} onClick={toggleNav}><PanelLeft/></button>
        <b className="cut grow">{chat.project && `${projectName(chat.project)} / `}{chat.title}</b>
        <button className="host" onClick={() => show('设备与安全')} title="设备与安全" aria-label="设备与安全"><i className={`dot ${workspace.online ? '' : 'wait'}`}/><span>{new URL(base).host} · {workspace.connectionLabel}</span></button>
        {canBrowse && <button className="icon" title="项目工作台" onClick={() => show('项目工作台')}><FolderOpen/></button>}
        <button className="icon" title="会话产出" onClick={() => openFile()}><FileText/></button>
        <button className="icon" title="会话选项" onClick={() => show('会话选项')}><Ellipsis/></button>
      </header>
      {(pendingElsewhere > 0 || unread.size > 0) && <button className="activityAlert" onClick={() => show('工作动态')}>
        {pendingElsewhere ? <ShieldCheck/> : <Activity/>}{[pendingElsewhere ? `${pendingElsewhere} 项待授权` : '',unread.size ? `${unread.size} 条新结果` : ''].filter(Boolean).join(' · ')}<span>查看</span>
      </button>}
      {(workspace.online && workspace.error || notice) && <div className="banner" role="alert">{notice || workspace.error}{!notice && workspace.error && <button onClick={() => workspace.sync()}>重试</button>}</div>}
      <CardActions.Provider value={cardActions}>
        <Thread key={chat.id} workspace={workspace} locate={locate} openFile={openFile} prepare={prepare}/>
      </CardActions.Provider>
      <footer><div className="column"><div className="composer">
        {running && !chat.run && <small className="muted">其他设备正在处理此会话，后续消息可排队。</small>}
        {!!chat.queue.length && <div className="turnQueue">
          <div className="row"><small className="grow">{chat.paused ? '排队已暂停' : `已排队 ${chat.queue.length} 条`} · 仅当前页面保留</small>
            {chat.paused && <button className="rust" disabled={running || !workspace.online || chat.uploading} onClick={() => workspace.advance(chat,true)}>继续发送</button>}</div>
          {chat.queue.map((turn,index) => <div className="row" key={index}>
            <span className="grow cut" title={turn.question}>{index+1}. {turn.question}</span>
            {!!turn.files.length && <small>{turn.files.length} 个附件</small>}
            <button disabled={chat.uploading || !!chat.draft || !!chat.files.length} onClick={() => {workspace.editQueued(chat,index);input.current?.focus()}}>编辑</button>
            <button title="取消排队" disabled={chat.uploading} onClick={() => workspace.removeQueued(chat,index)}><X/></button>
          </div>)}
        </div>}
        {unavailable && <div className="negative">该项目已不可用，仍可查看历史消息。请在电脑端检查共享设置。</div>}
        {route.missing && !chat.run && <div className="negative">{workspace.refreshing ? '正在核对已选模型…' : <>无法使用已选模型。<button onClick={() => show('选择模型')}>重新选择</button></>}</div>}
        <input hidden ref={upload} type="file" multiple onChange={event => {
          const files = chat.files.concat(Array.from(event.target.files || []))
          event.target.value = ''
          if (files.length > 8 || files.some(file => file.size > 10485760) || files.reduce((total,file)=>total+file.size,0) > 20971520) {
            setNotice('最多 8 个附件，每个不超过 10 MiB，合计不超过 20 MiB'); return
          }
          chat.files = files; update()
        }}/>
        {!!chat.files.length && <div className="pendingFiles">{chat.files.map((file,index) => <button className="muted attachment" key={index} disabled={chat.uploading} onClick={() => {chat.files.splice(index,1);update()}}><span className="cut">{file.name}</span><X/></button>)}</div>}
        <div className="draftLine"><textarea ref={input} aria-label="输入消息" enterKeyHint="enter" placeholder={chat.run ? '可以先写下一个问题…' : '输入消息，交给 BlockCell…'} disabled={chat.uploading || chat.removing}
          value={chat.draft} onChange={event => {chat.draft = event.target.value; update()}}
          onKeyDown={event => {
            if (canSend(event.nativeEvent,modifier,touch)) {
              event.preventDefault(); void workspace.send()
            }
          }}/>
        <button className="icon expandDraft" title="展开输入框" aria-label="展开输入框" disabled={chat.uploading || chat.removing} onClick={() => {
          const field = input.current!
          selection.current = {start:field.selectionStart,end:field.selectionEnd}
          show('编辑草稿')
        }}><Maximize2/></button></div>
        <div className="row bar">
          {!chat.project && <button className="icon" title="添加附件" disabled={chat.uploading} onClick={() => upload.current?.click()}><Paperclip/></button>}
          {workspace.supportsProjects && <button className={`icon ${chat.project ? 'rust' : ''}`} title={chat.files.length ? '请先移除附件' : '选择项目'} disabled={queuing || chat.uploading || !!chat.files.length} onClick={() => show('选择项目')}><FolderOpen/></button>}
          <button title="切换智能体" className="drop" onClick={() => show('选择智能体')}><Bot/><span className="cut">{workspace.agentName}</span><ChevronDown/></button>
          <span className="grow"/>
          <button title="选择模型" className="drop model" disabled={chat.uploading} onClick={() => show('选择模型')}><span className="cut">{route.missing ? '待选择' : route.model?.model || '自动选择'}</span><ChevronDown/></button>
          {chat.remote && !chat.run && <button className="icon" title="停止其他设备上的任务" disabled={!workspace.online} onClick={() => workspace.stop()}><Square/></button>}
          {chat.run && !chat.run.completed && <button className="icon" title="停止执行" disabled={!workspace.online || chat.run.stopping || (!!chat.run.ticket && !workspace.supportsRuns)} onClick={() => workspace.stop()}><Square/></button>}
          {(!chat.run || !!chat.draft.trim()) && <button id="send" className="primary" title={queuing ? '排队发送' : '发送消息'} disabled={route.missing || unavailable || !workspace.online || !workspace.ready || !chat.draft.trim() || chat.uploading || chat.loading || !!chat.entry && !chat.loaded} onClick={() => workspace.send()}>{chat.uploading ? <LoaderCircle className="busy"/> : queuing ? '排队' : <ArrowUp/>}</button>}
        </div>
      </div><div className="caption" role="status" data-hint={workspace.online && !chat.run ? '' : undefined}>{!workspace.online ? <>{workspace.connectionLabel} · 不会自动发送草稿{!workspace.connecting && <button className="rust" onClick={() => workspace.reconnect()}>立即重连</button>}</> : chat.queue.length ? '关闭页面后，尚未发送的排队消息将丢失。' : !chat.run ? (touch ? '回车换行 · 点箭头发送' : modifier ? '⌘ / Ctrl + Enter 发送 · Enter 换行' : 'Enter 发送 · Shift + Enter 换行') : !chat.run.ticket ? '当前任务不支持恢复授权，请保持在线。' : chat.run.accepted ? '任务已接收，可以关闭页面，稍后回来查看结果。' : '正在发送，请暂时保持页面打开。'}</div></div></footer>
    </main>
    {dialog && <Dialog key={dialog} title={dialog === '项目会话' ? projectName(folder) : dialog} close={close}>
      {dialog === '编辑草稿' && <>
        <textarea className="draftEditor" ref={editor} aria-label="编辑消息草稿" enterKeyHint="enter" placeholder="输入消息，回车换行…" value={chat.draft}
          onSelect={event => {selection.current = {start:event.currentTarget.selectionStart,end:event.currentTarget.selectionEnd}}}
          onChange={event => {
            selection.current = {start:event.target.selectionStart,end:event.target.selectionEnd}
            chat.draft = event.target.value
            update()
          }}/>
        <div className="row"><small className="grow">仅保留在当前页面，完成后不会发送</small><button className="primary" onClick={close}>完成</button></div>
      </>}
      {(dialog === '项目' || dialog === '选择项目') && <>
        <div className="section">{agent} · 可用项目</div>
        {workspace.projects.map(project => <button key={project.id} className="option" onClick={() => dialog === '项目' ? openProject(project.id) : useProject(project.id,true)}>
          <FolderOpen/><span className="grow cut">{project.name}<small>{recent.get(project.id)?.length ?? 0} 个会话 · 可读写</small></span>{chat.project === project.id && <Check/>}
        </button>)}
        {!workspace.projects.length && <p className="muted">{workspace.browseBeforeSend ? '暂无共享项目。请在电脑端的「设置 → Web 远程访问」中管理共享项目。' : '暂无可用项目，请在运行 BlockCell 的设备上添加项目。'}</p>}
        {dialog === '选择项目' && <p className="muted">{chat.bound ? '切换到另一个项目时将新建会话。' : '发送后，本会话将归入所选项目，智能体可读写该目录。'}</p>}
        {dialog === '选择项目' && chat.project && !chat.bound && <button className="option" onClick={() => {chat.project = undefined; close()}}>取消选择项目</button>}
      </>}
      {dialog === '项目会话' && <>
        {workspace.projects.some(project => project.id === folder) && <button className="primary" onClick={() => useProject(folder)}><SquarePen/>新建项目会话</button>}
        {groupSessions(recent.get(folder) ?? [],workspace.flags).map(([label,items]) => <div key={label}><div className="section">{label}</div>{items.map(row)}</div>)}
      </>}
      {dialog === '搜索会话' && <SessionSearch workspace={workspace} sessions={sessions} select={select}/>}
      {dialog === '已归档' && <><p className="muted">仅在此浏览器归档。打开会话后可从「会话选项」恢复。</p>{archived.map(row)}</>}
      {dialog === '工作动态' && <ActivityPanel workspace={workspace} select={select} groups={groups} unread={unread}/>}
      {dialog === '项目工作台' && (canBrowse && chat.project ? <ProjectPanel key={chat.id} chat={chat} agent={agent} project={chat.project}/> : <p className="muted">项目授权已变化，请重新打开。</p>)}
      {dialog === '会话产出' && <OutputPanel key={chat.id} chat={chat} agent={agent} initial={initialFile} canBrowse={canBrowse} openProject={() => show('项目工作台')}/>}
      {dialog === '会话选项' && <>
        {chat.entry && <button className="option" onClick={() => show('重命名会话')}><SquarePen/>重命名会话</button>}
        {chat.entry && flag !== 'archived' && <button className="option" onClick={() => organize(flag === 'pinned' ? undefined : 'pinned')}><Pin/>{flag === 'pinned' ? '取消置顶' : '置顶会话'}</button>}
        {chat.entry && <button className="option" disabled={flag !== 'archived' && (running || chat.uploading)} onClick={() => organize(flag === 'archived' ? undefined : 'archived')}><Archive/>{flag === 'archived' ? '恢复会话' : '归档会话'}</button>}
        <button className="option" onClick={() => show('工作动态')}><Activity/>工作动态</button>
        <button className="option" onClick={() => show('设置')}><Settings2/>设置</button>
        {chat.entry && /^s-web2-\d+-\d+-\d+-\d+$/.test(chat.id) && <button className="option negative" disabled={running || chat.uploading || chat.removing || !workspace.online} onClick={() => {setRemoveError('');setTarget({chat,updated:chat.entry?.updated_at});show('删除会话')}}><Trash2/>删除会话</button>}
      </>}
      {dialog === '删除会话' && <>
        <p className="cut">{target?.chat.title}</p><p>将从所有设备永久删除这段对话。项目文件、任务记录和产出文件会保留。</p>
        {removeError && <p className="negative" role="alert">{removeError}</p>}
        <div className="row"><span className="grow"/><button onClick={close}>取消</button><button className="outline negative" disabled={running || chat.removing} onClick={async () => {
          if (target?.chat !== chat || target.updated !== chat.entry?.updated_at) return setRemoveError('会话已有变化，请重新打开。')
          try { await workspace.remove(chat); close(); setNotice('会话已删除') }
          catch (error) { setRemoveError(error instanceof Error ? error.message : '删除失败，请刷新后重试。') }
        }}>确认删除</button></div>
      </>}
      {dialog === '重命名会话' && <form onSubmit={async event => {
        event.preventDefault()
        try { await workspace.rename(String(new FormData(event.currentTarget).get('name'))); close() }
        catch (reason) { close(); setNotice(String(reason)) }
      }}><input className="field" required maxLength={80} name="name" defaultValue={chat.title}/><button className="primary">保存</button></form>}
      {['选择智能体','选择模型','默认模型'].includes(dialog) && <Choices workspace={workspace} dialog={dialog} close={close} switchAgent={id => changeAgent(id,workspace.drafts())}/>}
      {dialog === '设置' && <Settings workspace={workspace} preferences={preferences} show={show}/>}
      {dialog === '设备与安全' && <Device workspace={workspace}/>}
      {dialog === '任务提醒与安装' && <AppAccess workspace={workspace}/>}
    </Dialog>}
  </div>
}

function App() {
  useLayoutEffect(followViewport,[])
  const preferences = usePreferences()
  const drafts = useRef(new Map<string,Draft[]>())
  const [logged, setLogged] = useState(authenticated)
  const [agent, setAgent] = useState(localStorage.getItem(prefix + 'agent') || 'default')
  if (!logged) return <Login done={() => setLogged(true)}/>
  return <Workbench key={agent} agent={agent} preferences={preferences} drafts={drafts.current.get(agent)} changeAgent={(value,saved) => {
    drafts.current.set(agent,saved)
    localStorage.setItem(prefix + 'agent',value)
    setAgent(value)
  }}/>
}

createRoot(document.getElementById('root')!).render(<App/>)
