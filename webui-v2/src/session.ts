export interface Message {
  role: string
  content: unknown
  tool_calls?: unknown[] | null
  media?: string[] | null
  outcome?: string | null
  steps?: string[]
}

export interface Entry {
  id: string
  name: string
  channel: string
  chat_id: string
  agent_id: string
  updated_at: string
  message_count: number
}

export function protocol(token: string) {
  return 'blockcell-auth.' + Array.from(new TextEncoder().encode(token), byte => byte.toString(16).padStart(2, '0')).join('')
}

export function approvalText(description: unknown, paths: string[] = []) {
  const labels = new Map([['operation','操作'], ['environment','执行环境'], ['sandbox_policy','权限范围'], ['command','命令'], ['program','程序']])
  const details = typeof description === 'string' ? [description] : Object.entries(description || {}).map(([key,value]) => {
    const text = /password|token|secret|cookie|authorization|api[_-]?key/i.test(key) ? '[已隐藏]' : typeof value === 'string' ? value : JSON.stringify(value)
    return `${labels.get(key) || key}：${text}`
  })
  return [...details, ...paths].join('\n').replace(/\bBearer\s+[^\s'";]+|\bsk-[\w-]{8,}/gi, '[已隐藏]')
    .replace(/((?:api[_-]?key|password|token|secret|cookie|authorization)["']?\s*(?:[:=]\s*|\s+))(?:"[^"]*"|'[^']*'|[^\s;,]+)/gi, '$1[已隐藏]')
}

export function visible(event: {channel?: string; agent_id?: string; chat_id?: string}, agent: string, chat: string) {
  return event.channel === 'ws' && (event.agent_id || 'default') === agent && event.chat_id === chat
}

function finalAnswer(message: Message) {
  return message.role === 'assistant' && !message.tool_calls?.length
}

export function completed(messages: Message[], previous: number, confirmed = false) {
  const fresh = messages.slice(previous)
  const last = fresh.at(-1)
  return !!last && finalAnswer(last) && last.outcome !== 'incomplete' && (confirmed || fresh.some(message => message.role === 'user'))
}

export function toolsUsed(messages: Message[]) {
  return messages.flatMap(message => message.role !== 'assistant' ? [] : (message.tool_calls || []).flatMap(value => {
    const tool = value as {name?:unknown; function?:{name?:unknown}} | null
    const name = tool?.function?.name || tool?.name
    return typeof name === 'string' ? [name] : []
  }))
}

type Row = Message & {content:string;steps:string[]}

export function history(messages: Message[]) {
  const rows:Row[] = []
  let steps:string[] = []
  for (const message of messages) {
    if (message.role === 'user') steps = []
    else if (!finalAnswer(message)) {
      if (message.tool_calls?.length) steps.push(...toolsUsed([message]))
      continue
    }
    const content = typeof message.content === 'string' ? message.content : Array.isArray(message.content)
      ? message.content.filter(part => part?.type === 'text').map(part => part.text).join('\n') : ''
    rows.push({...message,content,steps:message.steps ?? steps})
    steps = []
  }
  return rows
}

export function regeneration(rows:Row[]) {
  const question = rows.at(-2), reply = rows.at(-1)
  if (reply?.role !== 'assistant' || reply.outcome === 'incomplete' || question?.role !== 'user' || question.media?.length) return
  const text = question.content.trim()
  if (text && !text.startsWith('/')) return text
}
