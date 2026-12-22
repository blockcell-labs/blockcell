import { api, connect, logout, prefix, upload } from './api'
import {runLabel, terminalReceipt, toolStage} from '../../desktop/src/lib/web-run-state.ts'
import {cardRequest} from './cards'
import type {ChartFocus} from '../../desktop/src/lib/chat-ui'
import {deferPoll,syncDelay,trimHistory,type Flag} from './library'
import {fingerprint, groupActivity, retryText, type Receipt, type Watch} from './activity'
import { completed, history, visible, type Entry, type Message } from './session'
import {agentOptions, modelOptions, resolveModel, storedModel, type Agent, type Health, type Model} from './preferences'

export type Draft = Pick<Chat,'id'|'draft'|'files'|'project'|'bound'>
export type Project = {id:string; name:string}
type Approval = { request_id: string; tool_name: string; description: unknown; paths?: string[] }
type Frame = Approval & {
  is_error?: boolean
  type: string; channel: string; agent_id: string; chat_id: string; session_id?: string
  web_run?: string; status?: string; approvals?: Approval[]; decision?: boolean; ws_connection_id?: string
  message?: string; content?: string; delta?: string; tool?: string; stage?: string; media?: string[]
}
type Run = {
  ticket?: {web_run:string; resume_key:string}; accepted?: boolean; completed?: boolean
  question?: string; media?:string[]; answer: string; stage: string; before: number; started: number
  detached?: boolean; stopping?: boolean; approvals: Approval[]; steps: string[]
}
function randomHex(bytes: number) {
  return Array.from(crypto.getRandomValues(new Uint8Array(bytes)), byte => byte.toString(16).padStart(2, '0')).join('')
}
type Detail = { messages: Message[]; chat_id: string; agent_id: string; channel: string; total: number; start: number; generation: string }
export type Task = {id:string; label:string; status:string; origin_channel:string; origin_chat_id:string; progress?:string}

export class Chat {
  project?: string
  bound = false
  entry?: Entry
  items: Message[] = []
  total = 0
  start = 0
  generation = ''
  draft = ''
  files: File[] = []
  uploading = false
  name = ''
  run?: Run
  error = ''
  result = ''
  loaded = ''
  cachedTitle = ''
  chartFocus?: ChartFocus
  lastVisit = 0
  retrying = false
  loading = false
  revision = 0
  removing = false
  get time() { return this.run?.started || Date.parse(this.entry?.updated_at || '') || 0 }
  id: string
  constructor(id = 's-web2-' + crypto.getRandomValues(new Uint32Array(4)).join('-')) { this.id = id }
  get title() {
    if (this.entry?.name && this.entry.name !== this.id) return this.entry.name
    if (this.name) return this.name
    if (this.cachedTitle) return this.cachedTitle
    const first = this.items.find(item => item.role === 'user')
    return (first && history([first])[0]?.content.slice(0, 40)) || (this.entry ? `会话 · ${new Date(this.entry.updated_at).toLocaleString()}` : '新建会话')
  }
}

export class Workspace {
  agent: string
  key: string
  chats = new Map<string, Chat>()
  flags = new Map<string,Flag>()
  current: Chat
  online = false
  offline = false
  supportsRuns = false
  supportsActivity = false
  receipts: Receipt[] = []
  activityError = ''
  private activityRequest = 0
  private activityTimer?: number
  private streamFrame?: number
  private prompts = new Map<string,string>()
  private watches = new Map<string,Watch>()
  supportsProjects = false
  supportsWorkbench = false
  browseBeforeSend = false
  projects: Project[] = []
  agents = agentOptions([])
  health?: Health
  latency?: number
  agentError = ''
  modelError = ''
  refreshing = false
  preferred?: Model|null
  private overrides = new Map<string,Model|null>()
  models: Model[] = []
  tasks: Task[] = []
  error = ''
  ready = false
  private socket?: WebSocket
  private disposed = false
  private syncing = false
  private syncPending = false
  private visits = 0
  private peers?: BroadcastChannel
  private lastPeerSync = -Infinity
  private lastSync = -Infinity
  private delay = 800
  private retry?: number
  private handshake?: number
  private timer?: number
  private update: () => void

  constructor(agent: string, update: () => void, drafts:Draft[] = []) {
    this.agent = agent
    this.key = prefix + encodeURIComponent(agent) + ':'
    this.update = update
    const saved = localStorage.getItem(this.key + 'active')
    this.current = this.get(saved || new Chat().id)
    this.current.lastVisit = ++this.visits
    for (const draft of drafts) Object.assign(this.get(draft.id),draft)
    this.preferred = storedModel(localStorage.getItem(this.key + 'preferred'))
    for (const key of Object.keys(localStorage)) {
      if (key.startsWith(this.key + 'flag:')) this.readFlag(key)
      if (key.startsWith(this.key + 'model:')) {
        const model = storedModel(localStorage.getItem(key))
        if (model !== undefined) this.overrides.set(key.slice((this.key + 'model:').length),model)
      }
      if (key.startsWith(this.key + 'watch:')) {
        const id = key.slice((this.key + 'watch:').length)
        this.readWatch(id)
        const watch = this.watches.get(id)
        if (!watch || Date.now() - watch.started > 30 * 86400000) {
          localStorage.removeItem(key)
          this.watches.delete(id)
        }
      }
      if (!key.startsWith(this.key + 'pending:')) continue
      try {
        const {before, started, ticket:stored} = JSON.parse(localStorage.getItem(key)!)
        if (!Number.isSafeInteger(before) || before < 0 || !Number.isFinite(started)) continue
        const ticket = stored ? {web_run:stored.web_run, resume_key:stored.resume_key} : undefined
        if (ticket && (!/^[a-f0-9]{32}$/.test(ticket.web_run) || !/^[a-f0-9]{64}$/.test(ticket.resume_key))) continue
        const chat = this.get(key.slice((this.key + 'pending:').length))
        chat.run = {before, started, ticket, detached:true, answer:'', stage:'正在同步任务状态', approvals:[], steps:[]}
      } catch { localStorage.removeItem(key) }
    }
  }

  private get(id: string) {
    if (!this.chats.has(id)) this.chats.set(id, new Chat(id))
    return this.chats.get(id)!
  }

  drafts():Draft[] {
    return [...this.chats.values()].filter(chat => chat.draft || chat.files.length)
      .map(({id,draft,files,project,bound}) => ({id,draft,files,project,bound}))
  }

  get agentName() { return this.agents.find(item => item.id === this.agent)?.name || this.agent }
  get override() { return this.overrides.get(this.current.id) }
  get route() { return resolveModel(this.models,this.preferred,this.override) }

  chooseModel(model:Model|null|undefined, preferred:boolean) {
    const key = this.key + (preferred ? 'preferred' : 'model:' + this.current.id)
    if (model === undefined) localStorage.removeItem(key)
    else localStorage.setItem(key,JSON.stringify(model))
    if (preferred) this.preferred = model
    else if (model === undefined) this.overrides.delete(this.current.id)
    else this.overrides.set(this.current.id,model)
    this.update()
  }

  async refreshChoices() {
    if (this.refreshing) return
    this.refreshing = true
    this.update()
    const [agents,pool] = await Promise.allSettled([
      api<{agents?:{list?:Agent[]}}>('web-agents'),
      api<{model_selection:boolean; selection_entries:Model[]}>('pool/status?' + this.scope()),
    ])
    if (this.disposed) return
    this.refreshing = false
    this.agentError = agents.status === 'rejected' ? '智能体列表加载失败' : ''
    this.modelError = pool.status === 'rejected' ? '模型池加载失败' : ''
    if (agents.status === 'fulfilled') this.agents = agentOptions(agents.value.agents?.list || [])
    this.models = pool.status === 'fulfilled' && pool.value.model_selection ? modelOptions(pool.value.selection_entries || []) : []
    this.update()
  }

  async checkHealth() {
    const start = performance.now()
    const health = await api<Health>('health')
    if (!this.disposed) {
      this.health = health
      this.latency = Math.round(performance.now()-start)
      this.update()
    }
    return health
  }

  start() {
    localStorage.setItem(this.key + 'active',this.current.id)
    if (typeof BroadcastChannel !== 'undefined') {
      this.peers = new BroadcastChannel(this.key + 'poll')
      this.peers.onmessage = event => {
        if (event.data === 'synced') this.lastPeerSync = performance.now()
      }
    }
    this.open()
    void this.sync()
    void this.refreshChoices()
    document.addEventListener('visibilitychange', this.wake)
    window.addEventListener('storage',this.onStorage)
    window.addEventListener('online', this.wake)
    window.addEventListener('offline', this.loseNetwork)
    window.addEventListener('pageshow', this.wake)
  }

  dispose() {
    this.disposed = true
    this.peers?.close()
    this.peers = undefined
    if (this.streamFrame !== undefined) cancelAnimationFrame(this.streamFrame)
    clearTimeout(this.retry)
    clearTimeout(this.handshake)
    clearTimeout(this.timer)
    clearTimeout(this.activityTimer)
    this.socket?.close()
    document.removeEventListener('visibilitychange', this.wake)
    window.removeEventListener('storage',this.onStorage)
    window.removeEventListener('online', this.wake)
    window.removeEventListener('offline', this.loseNetwork)
    window.removeEventListener('pageshow', this.wake)
  }

  private wake = () => {
    if (this.offline && !navigator.onLine) return
    if (!this.socket || this.socket.readyState >= WebSocket.CLOSING) this.open()
    else if (document.hidden) this.schedule()
    else if (this.online) { this.resume(); void this.sync() }
  }

  private loseNetwork = () => {
    this.offline = true
    clearTimeout(this.retry)
    clearTimeout(this.timer)
    this.disconnect()
  }

  private disconnect() {
    clearTimeout(this.handshake)
    const socket = this.socket
    this.socket = undefined
    socket?.close()
    this.online = false
    for (const chat of this.chats.values()) {
      if (!chat.run) continue
      chat.run.detached = true
      chat.run.approvals = []
      chat.run.stage = '连接已断开，等待同步结果'
    }
    this.update()
  }

  reconnect() {
    if (!this.online && !this.disposed && !this.socket) this.open()
  }

  get connecting() { return !this.online && !!this.socket }
  get connectionLabel() { return this.online ? '在线' : this.offline ? '网络已断开' : '重连中' }

  private open() {
    clearTimeout(this.retry)
    clearTimeout(this.handshake)
    this.offline = false
    const socket = this.socket = connect()
    this.update()
    this.handshake = window.setTimeout(() => {
      if (socket === this.socket && !this.online) socket.close()
    }, 15000)
    socket.onopen = async () => {
      const reconnect = !!this.health
      const health = await this.checkHealth().catch(() => null)
      if (this.disposed || socket !== this.socket) return
      if (socket.readyState !== WebSocket.OPEN) return
      if (!health) return socket.close()
      if (reconnect) void this.refreshChoices()
      this.supportsRuns = health.web_runs === 1
      this.supportsActivity = this.supportsRuns && health.web_activity === 1
      this.supportsProjects = this.supportsRuns && health.web_projects === 1
      this.supportsWorkbench = this.supportsProjects && health.web_workbench === 1
      if (this.supportsProjects) {
        try {
          await this.refreshProjects()
        } catch {
          this.error = '无法核对项目授权，正在重新连接'
          return socket.close()
        }
        if (this.disposed || socket !== this.socket || socket.readyState !== WebSocket.OPEN) return
      } else this.projects = []
      clearTimeout(this.handshake)
      this.online = true
      this.delay = 800
      this.resume()
      if (this.syncing) void this.refreshActivity()
      this.update()
      void this.sync()
    }
    socket.onmessage = event => {
      if (this.disposed || socket !== this.socket) return
      let frame: Frame
      try { frame = JSON.parse(event.data) } catch { return }
      if (frame?.chat_id) this.receive(frame)
    }
    socket.onclose = event => {
      if (this.disposed || socket !== this.socket) return
      if (event.code === 4401) return logout()
      this.disconnect()
      this.retry = window.setTimeout(() => this.open(), this.delay * (0.8 + Math.random() * 0.2))
      this.delay = Math.min(15000, this.delay * 2)
    }
  }

  private scope() { return new URLSearchParams({agent: this.agent}) }

  private projectRequest = 0

  async refreshProjects() {
    const request = ++this.projectRequest
    const data = await api<{projects:Project[];bindings:Record<string,string>;browseBeforeSend?:boolean}>('web-projects?' + this.scope())
    if (this.disposed || request !== this.projectRequest) return
    this.projects = data.projects
    this.browseBeforeSend = data.browseBeforeSend === true
    for (const [id, project] of Object.entries(data.bindings)) {
      const chat = this.get(id)
      chat.project = project
      chat.bound = true
    }
    this.update()
  }

  projectName(chat: Chat) {
    return this.projects.find(project => project.id === chat.project)?.name
  }

  private resume() {
    if (!this.supportsRuns || this.socket?.readyState !== WebSocket.OPEN) return
    for (const chat of this.chats.values()) {
      if (!chat.run?.ticket || chat.run.completed) continue
      this.transmit({type:'web_resume',agent_id:this.agent,chat_id:chat.id,...chat.run.ticket})
    }
  }

  private schedule() {
    if (this.disposed || this.offline) return
    clearTimeout(this.timer)
    const delay = syncDelay(document.hidden,this.chats.values(),this.receipts)
    this.timer = window.setTimeout(() => {
      const now = performance.now()
      const currentDelay = syncDelay(document.hidden,this.chats.values(),this.receipts)
      if (deferPoll(currentDelay,now-this.lastPeerSync,now-this.lastSync)) return this.schedule()
      this.resume()
      void this.sync()
    }, delay)
  }

  async sync(changed = false) {
    if (this.disposed || this.offline) return
    if (this.syncing) { this.syncPending ||= changed; return }
    clearTimeout(this.timer)
    this.syncing = true
    try {
      const entries: Entry[] = []
      const query = this.scope()
      query.set('limit', '100')
      do {
        const page = await api<{sessions:Entry[]; next_cursor:number|null}>('sessions?' + query)
        if (this.disposed) return
        entries.push(...page.sessions)
        if (!page.next_cursor || page.next_cursor <= Number(query.get('cursor'))) break
        query.set('cursor', String(page.next_cursor))
      } while (true)
      const seen = new Set<string>()
      for (const entry of entries) {
        if (!entry.chat_id || !visible(entry, this.agent, entry.chat_id) || entry.chat_id === 'default') continue
        this.get(entry.chat_id).entry = entry
        seen.add(entry.chat_id)
      }
      for (const chat of this.chats.values()) {
        if (chat.entry && !seen.has(chat.id) && !chat.run && !chat.uploading && !chat.removing && !chat.draft && !chat.files.length) {
          this.chats.delete(chat.id)
          if (chat === this.current) this.current = this.get(new Chat().id)
        }
        if (!chat.entry && chat.run?.detached && !chat.run.ticket && Date.now() - chat.run.started > 120000) {
          chat.error = '暂时无法确认任务是否已接收，请先查看会话记录，避免重复发送。'
          this.finish(chat)
        }
      }
      this.error = ''
      this.ready = true
      this.lastSync = performance.now()
      if (!document.hidden) this.peers?.postMessage('synced')
      if (this.online) void this.refreshActivity()
      this.update()
      await Promise.all([...this.chats.values()].filter(chat => chat === this.current || chat.run?.detached).map(chat => this.load(chat)))
    } catch (error) {
      this.error = `无法同步会话：${String(error)}`
    } finally {
      this.syncing = false
      this.update()
      if (this.syncPending) {
        this.syncPending = false
        void this.sync()
      } else this.schedule()
    }
  }

  async load(chat: Chat, force = false, earlier = false) {
    const entry = chat.entry
    if (!entry || chat.loading || (chat.run && !chat.run.detached) || (!force && chat.loaded === entry.updated_at && !chat.run)) return
    const revision = chat.revision
    chat.loading = true
    this.update()
    try {
      const query = this.scope()
      query.set('limit', '100')
      if (earlier) {
        query.set('before', String(chat.start))
        query.set('generation', chat.generation)
      }
      const detail = await api<Detail>(`sessions/${encodeURIComponent(entry.id)}?${query}`)
      if (this.disposed || revision !== chat.revision) return
      if (!visible(detail, this.agent, chat.id)) throw new Error('会话标识不匹配')
      if (earlier) {
        chat.items = [...detail.messages, ...chat.items]
        chat.start = detail.start
        chat.error = ''
        return
      }
      const run = chat.run
      if (run?.completed && detail.total > run.before && detail.messages.at(-1)?.outcome === 'incomplete') this.finish(chat)
      else if (run?.detached && (!run.ticket || run.completed || (this.online && !this.supportsRuns)) && detail.total > run.before && completed(detail.messages, 0)) this.finish(chat)
      else if (run?.detached) {
        if (!run.accepted) run.stage = '正在同步结果，未重复发送'
        if (detail.total > run.before) run.question = undefined
      }
      chat.start = detail.start
      chat.generation = detail.generation
      chat.total = detail.total
      if (chat.items.at(-1)?.content !== detail.messages.at(-1)?.content) chat.chartFocus = undefined
      chat.items = detail.messages
      chat.cachedTitle = ''
      chat.loaded = entry.updated_at
      chat.error = ''
    } catch (error) {
      chat.error = `读取会话失败：${String(error)}`
    } finally {
      chat.loading = false
      trimHistory(this.chats.values(),this.current)
      this.update()
    }
  }

  select(chat = new Chat()) {
    this.current = chat
    chat.lastVisit = ++this.visits
    this.chats.set(chat.id, chat)
    trimHistory(this.chats.values(),chat)
    localStorage.setItem(this.key + 'active', chat.id)
    this.update()
    void this.load(chat)
  }

  private finish(chat: Chat) {
    if (chat.run?.ticket && this.supportsActivity) {
      clearTimeout(this.activityTimer)
      this.activityTimer = window.setTimeout(() => void this.refreshActivity(), 400)
    }
    const key = this.key + 'pending:' + chat.id
    const saved = localStorage.getItem(key)
    if (saved) {
      try {
        if (JSON.parse(saved).ticket?.web_run === chat.run?.ticket?.web_run) localStorage.removeItem(key)
      } catch { localStorage.removeItem(key) }
    }
    chat.run = undefined
    chat.revision++
  }

  private receive(frame: Frame) {
    const chat = this.chats.get(frame.chat_id)
    if (!chat || !visible(frame, this.agent, chat.id)) return
    const run = chat.run
    if (frame.type === 'session_renamed') { void this.sync(true); return }
    if (!run) return
    if (frame.ws_connection_id?.startsWith('web2:') && frame.ws_connection_id !== 'web2:' + run.ticket?.web_run) return
    if (frame.type === 'web_status') {
      if (!run.ticket || frame.web_run !== run.ticket.web_run) return
      if (frame.status === 'accepted') {
        if (chat.project) chat.bound = true
        if (run.completed) return
        if ((!run.accepted || run.detached) && !run.stopping) run.stage = '任务已接收，等待执行'
        run.accepted = true
        run.approvals = frame.approvals || []
        if (frame.decision === false) run.stage = '授权已处理或过期，未重复执行'
        if (run.approvals.length) run.stage = '等待授权'
      } else if (frame.status === 'completed') {
        if (run.completed) return
        if (chat === this.current && !document.hidden && !run.detached) this.markRead(run.ticket.web_run)
        run.completed = true
        run.approvals = []
        run.stage = '执行完成，正在同步结果'
        run.detached = true
        void this.sync(true)
      } else if (frame.status === 'storage_error' && (run.detached || run.accepted)) {
        run.stage = '暂时无法读取任务回执，将自动重试'
      } else {
        const reason: Record<string,string> = {busy:'当前较忙，任务未提交，请稍后重试',storage_error:'无法保存任务状态',unavailable:'无法确认任务状态，请先查看历史记录，避免重复执行'}
        const ended = ['failed','cancelled','interrupted'].includes(frame.status || '')
        if (frame.status === 'project_denied') {
          chat.result = '项目共享设置或目录已变化，任务未执行。请重新选择项目。'
          void this.refreshProjects().then(this.update).catch(() => {})
        } else chat.result = ended ? runLabel(frame.status) : reason[frame.status || ''] || '无法确认任务状态'
        if (!chat.draft && !run.accepted) chat.draft = run.question || ''
        this.finish(chat)
        if (ended) {
          chat.loaded = ''
          void this.sync(true)
        }
      }
      this.update()
      return
    }
    if (run.detached && !['confirm_request','confirm_expired'].includes(frame.type)) return
    switch (frame.type) {
      case 'session_bound': run.stage = '会话已连接，等待执行'; break
      case 'thinking': run.stage = '正在思考'; break
      case 'token':
        run.answer += frame.delta || ''
        run.stage = '正在回复'
        if (chat === this.current && this.streamFrame === undefined) {
          this.streamFrame = requestAnimationFrame(() => {
            this.streamFrame = undefined
            this.update()
          })
        }
        return
      case 'stream_reset': run.answer = ''; break
      case 'tool_call_start':
        run.stage = frame.tool === 'camera_capture' ? '正在使用摄像头' : '正在使用 ' + (frame.tool || frame.tool_name || '工具')
        run.steps.push(frame.tool || frame.tool_name || '工具')
        break
      case 'tool_call_result':
        if (!run.stopping && !run.approvals.length) run.stage = toolStage(frame.tool || frame.tool_name, frame.is_error === true)
        break
      case 'agent_stage': run.stage = frame.stage || run.stage; break
      case 'confirm_request':
        if (frame.request_id && !run.approvals.some(item => item.request_id === frame.request_id)) run.approvals.push(frame)
        run.stage = '等待授权'
        break
      case 'confirm_expired': run.approvals = run.approvals.filter(item => item.request_id !== frame.request_id); break
      case 'message_done':
        if (run.ticket && chat === this.current && !document.hidden) this.markRead(run.ticket.web_run)
        chat.items = [...chat.items,{role:'user', content:run.question, media:run.media}, {role:'assistant', content:frame.content || run.answer, media:frame.media, steps:run.steps}]
        chat.total++
        this.finish(chat)
        void this.sync(true)
        break
      case 'error':
        chat.error = frame.message || '执行失败'
        if (!chat.draft) chat.draft = run.question || ''
        this.finish(chat)
        break
      default: return
    }
    this.update()
  }

  private transmit(payload: object) {
    if (!this.socket || this.socket.readyState !== WebSocket.OPEN) throw new Error('连接尚未建立，请稍后重试')
    this.socket.send(JSON.stringify(payload))
  }

  async send() {
    const chat = this.current
    const {model,missing} = this.route
    if (missing) return
    const question = chat.draft.trim()
    if (!question || chat.run || chat.uploading || chat.removing || chat.loading || (chat.entry && !chat.loaded) || !this.ready || !this.online) return
    if (chat.project && (!this.supportsProjects || !this.projectName(chat) || chat.files.length || question.startsWith('/'))) {
      chat.error = !this.projectName(chat) ? '项目不可用，请在电脑端检查共享设置。' : '项目会话不支持工作区附件和斜杠指令。'
      this.update()
      return
    }
    chat.uploading = true
    chat.error = ''
    chat.result = ''
    this.update()
    try {
      const media = []
      for (const file of chat.files) media.push(await upload(file, this.agent))
      if (this.disposed) return
      const started = Date.now(), before = chat.total
      const ticket = this.supportsRuns && !question.startsWith('/') ? {web_run:randomHex(16),resume_key:randomHex(32)} : undefined
      const pushDevice = ticket && this.supportsActivity && this.health?.web_push === 1 ? localStorage.getItem(this.key + 'push') || undefined : undefined
      if (ticket && this.supportsActivity) {
        const digest = await fingerprint(ticket.web_run,question)
        if (this.disposed) return
        const watch:Watch = {started, digest, project:chat.project, attached:media.length > 0, push:!!pushDevice}
        this.saveWatch(ticket.web_run,watch)
        this.prompts.set(ticket.web_run,question)
        if (this.prompts.size > 100) this.prompts.delete(this.prompts.keys().next().value!)
      }
      localStorage.setItem(this.key + 'active', chat.id)
      localStorage.setItem(this.key + 'pending:' + chat.id, JSON.stringify({before, started, ticket}))
      chat.run = {question, media, answer:'', stage:'正在发送', started, before, ticket, steps:[], approvals:[]}
      this.transmit({type:'chat', agent_id:this.agent, chat_id:chat.id, content:question, media, web_project:chat.project, model_selection:model,push_device:pushDevice,...ticket,...cardRequest(question,chat.project,chat.chartFocus)})
      chat.chartFocus = undefined
      chat.revision++
      if (!chat.name && !chat.items.length) chat.name = question.slice(0, 40)
      chat.draft = ''
      chat.files = []
    } catch (error) {
      this.finish(chat)
      chat.error = String(error)
    } finally {
      chat.uploading = false
      this.update()
    }
  }

  stop() {
    const chat = this.current
    if (!chat.run || !this.online || (chat.run.ticket && !this.supportsRuns)) return
    this.transmit({type:chat.run.ticket ? 'web_cancel' : 'cancel', agent_id:this.agent, chat_id:chat.id, ...chat.run.ticket})
    chat.run.stopping = true
    chat.run.stage = '正在停止任务…'
    this.update()
  }

  untrack() {
    if (!this.current.run?.detached || this.current.run.ticket) return
    this.finish(this.current)
    this.update()
  }

  approve(request: Approval, approved: boolean) {
    const run = this.current.run
    if (!run?.approvals.includes(request) || !this.online) return
    if (run.ticket) {
      if (!this.supportsRuns) return
      this.transmit({type:'web_decision',agent_id:this.agent,chat_id:this.current.id,...run.ticket,request_id:request.request_id,approved})
    } else {
      this.transmit({type:'confirm_response', request_id:request.request_id, approved})
    }
    run.approvals = run.approvals.filter(item => item !== request)
    run.stage = '已提交授权选择，等待执行结果'
    this.update()
  }

  private onStorage = (event:StorageEvent) => {
    const prefix = this.key + 'watch:'
    if (event.key === null) {this.watches.clear(); this.flags.clear()}
    else if (event.key.startsWith(this.key + 'flag:')) this.readFlag(event.key)
    else if (event.key.startsWith(prefix)) this.readWatch(event.key.slice(prefix.length))
    else return
    this.update()
  }

  private readFlag(key:string) {
    const id = key.slice((this.key + 'flag:').length)
    const flag = localStorage.getItem(key)
    if (flag === 'pinned' || flag === 'archived') this.flags.set(id,flag)
    else this.flags.delete(id)
  }

  flag(chat:Chat, flag?:Flag) {
    const key = this.key + 'flag:' + chat.id
    if (flag) localStorage.setItem(key,flag)
    else localStorage.removeItem(key)
    this.readFlag(key)
    this.update()
  }

  async remove(chat:Chat) {
    if (chat !== this.current || chat.removing || !chat.entry || chat.loading || chat.uploading || chat.run || chat.draft || chat.files.length) {
      throw new Error('请先处理当前任务、草稿或附件。')
    }
    chat.removing = true
    this.update()
    try {
      const result = await api<{deleted:boolean}>('web-sessions/remove','POST',{agent:this.agent,chat:chat.id,updated_at:chat.entry.updated_at})
      if (!result.deleted) throw new Error('未确认删除，请刷新后再试。')
      chat.revision++
      this.chats.delete(chat.id)
      this.flag(chat)
      this.overrides.delete(chat.id)
      localStorage.removeItem(this.key + 'model:' + chat.id)
      this.markRead(...this.receipts.filter(item => item.chat === chat.id).map(item => item.id))
      if (chat === this.current) this.select()
    } finally { chat.removing = false; this.update() }
  }

  private readWatch(id:string) {
    this.watches.delete(id)
    try {
      const value = JSON.parse(localStorage.getItem(this.key + 'watch:' + id) || 'null')
      if (Number.isFinite(value?.started) && typeof value.digest === 'string') this.watches.set(id,value)
    } catch { return }
  }

  private saveWatch(id:string, watch:Watch) {
    this.watches.set(id,watch)
    try { localStorage.setItem(this.key + 'watch:' + id,JSON.stringify(watch)) }
    catch { this.activityError = '浏览器存储不足，已读状态仅在本页有效。' }
  }

  watch(id:string) { return this.watches.get(id) }

  markRead(...ids:string[]) {
    for (const id of ids) {
      const watch = this.watch(id)
      if (watch && !watch.read) this.saveWatch(id,{...watch,read:true})
    }
    if (ids.length) this.update()
  }

  get groups() {
    const live:Receipt[] = []
    for (const chat of this.chats.values()) {
      const run = chat.run
      if (!run || run.completed) continue
      live.push({id:run.ticket?.web_run || 'legacy:'+chat.id, chat:chat.id, created:run.started/1000, status:run.approvals.length ? 'waiting' : 'accepted'})
    }
    return groupActivity(this.receipts, live)
  }

  async refreshActivity() {
    const request = ++this.activityRequest
    if (!this.supportsActivity) { this.receipts = []; return }
    try {
      const {runs} = await api<{runs:Receipt[]}>('web-runs?' + this.scope())
      if (this.disposed || request !== this.activityRequest) return
      this.receipts = runs
      this.activityError = ''
      for (const run of runs) {
        if (run.status === 'completed') this.prompts.delete(run.id)
        const chat = this.chats.get(run.chat)
        if (chat?.run?.ticket && !chat.run.completed && terminalReceipt(run,chat.id,chat.run.ticket.web_run)) {
          this.receive({type:'web_status',channel:'ws',agent_id:this.agent,chat_id:chat.id,web_run:run.id,status:run.status} as Frame)
        }
      }
    } catch {
      if (this.disposed || request !== this.activityRequest) return
      this.activityError = '任务状态未更新，正在显示上次记录。'
    }
    this.update()
  }

  async prepareRetry(item:Receipt) {
    const watch = this.watch(item.id)
    const chat = this.chats.get(item.chat)
    if (!watch || !chat || !['failed','interrupted','cancelled'].includes(item.status)) throw new Error('请打开原会话检查执行结果。')
    if (chat.retrying) throw new Error('正在读取原指令，请稍候。')
    chat.retrying = true
    try { return await this.restorePrompt(chat,item,watch) }
    finally {
      chat.retrying = false
      trimHistory(this.chats.values(),this.current)
    }
  }

  private async restorePrompt(chat:Chat,item:Receipt,watch:Watch) {
    if (chat.entry && !chat.loaded) await this.load(chat)
    const candidates = history(chat.items).filter(message => message.role === 'user').map(message => message.content).reverse()
    const question = this.prompts.get(item.id) || await retryText(item.id,watch.digest,candidates)
    if (!question) throw new Error('无法核对原指令，请在原会话中手动重新输入。')
    if (watch.project !== chat.project || (chat.project && !this.projectName(chat))) throw new Error('项目授权或绑定已变化，请先核对项目。')
    if (chat.run || chat.uploading || chat.loading || chat.files.length || (chat.draft && chat.draft !== question)) throw new Error('原会话有任务或草稿，请先处理。')
    chat.draft = question
    chat.result = (watch.attached ? '请重新添加原附件。' : '') + '原任务可能已部分执行，请核对后再发送。'
    this.markRead(item.id)
    return chat
  }

  async activity() {
    void this.refreshActivity()
    const {tasks} = await api<{tasks:Task[]}>('tasks?' + this.scope())
    this.tasks = tasks.filter(task => task.origin_channel === 'ws')
    this.update()
  }

  async rename(name: string) {
    const chat = this.current
    if (!chat.entry || !name.trim()) return
    await api(`sessions/${encodeURIComponent(chat.entry.id)}/rename?${this.scope()}`, 'PUT', {name:name.trim()})
    chat.entry.name = name.trim()
    this.update()
  }
}
