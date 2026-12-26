import type {Chat} from './workspace'

export type Flag = 'pinned'|'archived'

export function trimHistory(chats:Iterable<Chat>, current:Chat) {
  const idle:Chat[] = []
  for (const chat of chats) {
    if (chat === current || !chat.entry || !chat.loaded || !chat.items.length || chat.run || chat.draft || chat.files.length ||
        chat.loading || chat.uploading || chat.removing || chat.error || chat.result || chat.retrying) continue
    idle.push(chat)
  }
  if (idle.length <= 8) return
  idle.sort((first,second) => second.lastVisit-first.lastVisit)
  for (const chat of idle.slice(8)) {
    chat.cachedTitle = chat.title
    chat.items = []
    chat.loaded = ''
    chat.start = 0
    chat.generation = ''
  }
}

export function deferPoll(delay:number, peerAge:number, localAge:number) {
  return delay === 60000 && peerAge < 35000 && localAge < 180000
}

export function projectSessions<Item extends {project?:string}>(items:Item[]) {
  const projects = new Map<string,Item[]>()
  for (const item of items) {
    if (!item.project) continue
    const group = projects.get(item.project)
    if (group) group.push(item)
    else projects.set(item.project,[item])
  }
  return projects
}

export function syncDelay(hidden:boolean, chats:Iterable<{run?:{detached?:boolean};queue?:unknown[];paused?:boolean}>, receipts:{status:string}[], subscribed=false) {
  let busy = false
  for (const chat of chats) {
    if (chat.run?.detached || (chat.queue?.length && !chat.paused && !chat.run)) return 2500
    if (chat.run) busy = true
  }
  if (busy || receipts.some(item => item.status === 'accepted' || item.status === 'waiting')) return 15000
  return hidden ? 60000 : subscribed ? 45000 : 15000
}

function day(date:Date) {
  return Date.UTC(date.getFullYear(),date.getMonth(),date.getDate()) / 86400000
}

export function groupSessions<Item extends {id:string;time:number}>(items:Item[], flags:Map<string,Flag>, today = new Date()) {
  const groups = new Map<string,Item[]>(['置顶','今天','昨天','近七天','更早'].map(label => [label,[]]))
  for (const item of items) {
    const flag = flags.get(item.id)
    if (flag === 'archived') continue
    const age = day(today) - day(new Date(item.time))
    const group = flag === 'pinned' ? '置顶' : age <= 0 ? '今天' : age === 1 ? '昨天' : age < 7 ? '近七天' : '更早'
    groups.get(group)!.push(item)
  }
  return [...groups].filter(([,rows]) => rows.length)
}

export function latestMatch(messages:{content:string}[], query:string) {
  const term = query.trim().toLowerCase()
  if (term) for (let index = messages.length - 1; index >= 0; index--) {
    if (messages[index].content.toLowerCase().includes(term)) return index
  }
  return -1
}
