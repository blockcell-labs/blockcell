import { API, type SessionDetail, type SessionMessage } from './api';
import type { ChatMessage, SessionSummary, ToolCall } from './types';
import type { TaskCard } from './fixtures';
import { validPath } from './attachments';
import { decodeTool } from './tool-events';

export function desktopSession(session: SessionSummary): boolean {
  return !session.serverId || (session.channel === 'ws' && session.accountId === undefined);
}

export function sessionKey(channel: string, account: string | null | undefined, chat: string): string {
  if (channel === 'ws' && account == null && chat !== 'new' && !chat.startsWith('@') && !(chat in Object.prototype)) return chat;
  return `@${JSON.stringify([channel, account, chat])}`;
}

export function taskBelongsTo(task: TaskCard, session: SessionSummary): boolean {
  return !!task.sessionId && task.agent === session.agent && task.sessionId === (session.chatId ?? session.id) &&
    (task.originChannel ?? 'ws') === (session.channel ?? 'ws') && task.originAccountId === session.accountId;
}

interface AgentOption {
  id: string;
  name: string;
  model?: string;
}

/**
 * 可选智能体来自 config 的 `agents.list`。
 * `list` 为空时网关只有一个隐式 default（见 `AgentsConfig::list` 的注释），
 * 所以 default 不是占位符，而是真实存在的那个智能体。
 */
export function readAgents(config: Record<string, unknown> | null): AgentOption[] {
  const agents = config?.agents as { list?: unknown } | undefined;
  const raw = Array.isArray(agents?.list) ? agents.list : [];
  const out: AgentOption[] = [];
  for (const item of raw) {
    if (!item || typeof item !== 'object') continue;
    const row = item as { id?: unknown; name?: unknown; enabled?: unknown; model?: unknown };
    if (typeof row.id !== 'string' || !row.id) continue;
    if (row.enabled === false) continue;
    out.push({
      id: row.id,
      name: typeof row.name === 'string' && row.name ? row.name : row.id,
      model: typeof row.model === 'string' ? row.model : undefined,
    });
  }
  if (!out.some((a) => a.id === 'default')) {
    out.unshift({ id: 'default', name: 'default' });
  }
  return out;
}

function parse(value: unknown): unknown {
  if (typeof value !== 'string') return value;
  try { return JSON.parse(value); } catch { return value; }
}

function contentText(content: unknown): string {
  if (typeof content === 'string') return content;
  return Array.isArray(content) ? content.flatMap(part =>
    part?.type === 'text' && typeof part.text === 'string' ? [part.text] : []).join('\n') : '';
}

export function checkHistory(detail: SessionDetail, session: SessionSummary) {
  if (detail.agent_id !== session.agent || detail.chat_id !== session.chatId || detail.channel !== session.channel ||
      (detail.account_id ?? undefined) !== session.accountId || detail.session_id !== session.serverId) {
    throw new Error('返回的会话与当前选择不一致');
  }
}

const sources = new WeakMap<ChatMessage, {stub:ChatMessage; question:ChatMessage}>();

export function historySource(reply: ChatMessage) { return sources.get(reply); }

export function decodePage(session: SessionSummary, detail: SessionDetail, stubs: ChatMessage[]) {
  checkHistory(detail,session);
  const offsets = detail.turns;
  const base = detail.offset;
  if (!offsets || base === undefined || offsets.length !== stubs.length || detail.start !== stubs[0]?.history?.turn) {
    throw new Error('会话历史已变化');
  }
  return offsets.map((offset,index) => {
    const stub = stubs[index];
    const expected = stub.history!;
    if (offset !== expected.offset || (expected.id && detail.messages[offset-base]?.id !== expected.id)) throw new Error('历史记录已变化');
    const next = offsets[index+1] ?? base+detail.messages.length;
    const rows = historyMessages(session.id,detail.messages.slice(offset-base,next-base),offset);
    const question = rows.find(row=>row.role==='user');
    if (question) for (const row of rows) sources.set(row,{stub,question});
    return rows;
  });
}

export function decodeRange(session: SessionSummary, detail: SessionDetail, marker: ChatMessage, start: number, end: number, source?: ChatMessage) {
  checkHistory(detail, session);
  const range = marker.history!;
  const base = detail.offset;
  const offsets = detail.turns;
  if (detail.generation !== range.generation || detail.start !== start || base === undefined || !offsets ||
      offsets.length !== end-start || offsets[0] !== base || (start === 0 && base !== 0) ||
      (end === range.count && base + detail.messages.length !== range.boundary)) throw new Error('会话历史已变化');
  return offsets.map((offset, index) => {
    const next = offsets[index+1] ?? base + detail.messages.length;
    if (offset >= next || next > base+detail.messages.length) throw new Error('无效的历史偏移');
    const rows = historyMessages(session.id, detail.messages.slice(offset-base,next-base), offset);
    const question = rows.find(row=>row.role==='user');
    if (question && source) for (const row of rows) sources.set(row,{stub:source,question});
    return rows;
  });
}

export async function readOutline(session: SessionSummary, marker: ChatMessage, start: number, end: number, signal: AbortSignal) {
  const generation = marker.history?.generation;
  if (!session.serverId) throw new Error('会话不存在');
  const page = await API.session(session.serverId, session.agent,{limit:end-start,before:end,outline:true,generation,signal});
  checkHistory(page,session);
  if (page.generation !== generation || page.start !== start || page.index?.length !== end-start) throw new Error('会话历史已变化');
  return page.index;
}

export function finishPreview(detail: SessionDetail, preview: NonNullable<ChatMessage['preview']>) {
  const base = detail.offset ?? 0;
  const offsets = detail.turns ?? [];
  let index = offsets.length-1;
  for (; index >= 0; index--) {
    const row = detail.messages[offsets[index]-base];
    if (row?.role === 'user' && (preview.anchor ? row.id === preview.anchor : contentText(row.content) === preview.question)) break;
  }
  if (index < 0) throw new Error('历史已变化，请重新加载');
  const next = offsets[index+1];
  return next === undefined ? detail : {...detail, turns:offsets.slice(0,index+1), messages:detail.messages.slice(0,next-base)};
}

export function indexedHistory(id: string, detail: SessionDetail): ChatMessage[] {
  const rows: ChatMessage[] = [];
  if (!detail.provisional && detail.start && !detail.index?.length) {
    rows.push({id:`${id}-older`,role:'user',text:'',time:'',history:{turn:0,offset:0,boundary:detail.offset!,
      count:detail.start,remaining:detail.start,generation:detail.generation}});
  }
  for (const [turn, item] of (detail.index ?? []).entries()) {
    rows.push({id:`${id}-m${item.offset}`,role:'user',text:item.question,time:'',
      history:{turn,offset:item.offset,id:item.id,boundary:detail.offset!}});
    if (item.tools?.length) {
      const history = rows.at(-1)!.history;
      rows.push(...historyMessages(id, item.tools).map(row => ({...row,history})));
    }
  }
  const messages = rows.concat(historyMessages(id, detail.messages, detail.offset));
  if (detail.provisional && messages.length) {
    const user = [...detail.messages].reverse().find(row=>row.role==='user');
    messages[0].preview = {length:messages.length,anchor:user?.id,question:contentText(user?.content)};
  }
  return messages;
}

export function historyMessages(id: string, messages: SessionMessage[], offset = 0): ChatMessage[] {
  const rows: ChatMessage[] = [];
  const pending = new Map<string, ToolCall>();
  let group: ChatMessage | undefined;
  let traceId: string | undefined;
  for (const [index, message] of messages.entries()) {
    if (message.role === 'tool') {
      const callId = message.tool_call_id;
      if (!callId) continue;
      const call = pending.get(callId);
      if (!call) continue;
      pending.delete(callId);
      const result = decodeTool({ call_id: callId, tool: call.name, outcome: message.outcome, result: parse(message.content) });
      if (result) Object.assign(call, result, { id: call.id, args: call.args });
      continue;
    }
    pending.clear();
    const text = contentText(message.content);
    const position = message.position ?? offset + index;
    const base = { id: `${id}-m${position}`, time: '', text };
    if (message.role === 'user') {
      group = undefined;
      traceId = message.id;
      const paths = Array.isArray(message.media) ? message.media.filter((path): path is string =>
        typeof path === 'string' && validPath(path)).slice(0, 8) : [];
      const refs = [...new Set(paths)].map(path => ({ id: path, path, kind: 'file' as const,
        icon: 'i-clip', name: path.split('/').pop()! }));
      if (text.trim() || refs.length) rows.push({ ...base, role: 'user', refs,
        ...(message.execution_mode === 'plan_only' ? { planOnly: true } : {}) });
      continue;
    }
    if (message.role !== 'assistant') continue;
    const tools: ToolCall[] = [];
    for (const entry of Array.isArray(message.tool_calls) ? message.tool_calls : []) {
      const start = decodeTool({ type: 'tool_call_start', step: position, call_id: entry?.id,
        tool: entry?.function?.name, params: parse(entry?.function?.arguments) });
      if (!start || pending.has(entry.id)) continue;
      start.status = 'unknown';
      start.summary = '执行结果未确认';
      pending.set(entry.id, start);
      tools.push(start);
    }
    const incomplete = message.outcome === 'incomplete';
    if (!text.trim() && !tools.length && !incomplete) continue;
    if (!group) {
      group = { ...base, text:'', role: 'assistant', meta: '历史消息', historySessionId: id, tools: [], ...(traceId && {traceId}) };
      rows.push(group);
    }
    if (tools.length && text.trim() && !incomplete) {
      (group.phases ??= []).push({after:group.tools!.length,text});
    } else if (text.trim()) group.text = text;
    group.tools!.push(...tools);
    if (incomplete) {
      group.meta = '未完成';
      group.incomplete = true;
      group.stopped = index === messages.length - 1;
    }
    if (!tools.length) group = undefined;
  }
  return rows;
}

const searchable = new WeakMap<ChatMessage, string>();

export async function compressReply(message: ChatMessage) {
  if (typeof CompressionStream === 'undefined' || typeof DecompressionStream === 'undefined' ||
      message.role !== 'assistant' || message.text.length < 2048 || message.history || message.compressedText ||
      message.streaming || message.failed || message.stopped || message.incomplete || message.knowledgeDrafts?.length ||
      message.approval || message.drafts?.length) return;
  const blob = new Blob([JSON.stringify(message.text)]);
  const compressedText = await new Response(blob.stream().pipeThrough(new CompressionStream('gzip'))).blob();
  if (compressedText.size >= message.text.length) return;
  return {...message, text:message.text.slice(0,120), compressedText};
}

export async function expandReply(message: ChatMessage): Promise<ChatMessage> {
  if (!message.compressedText) return message;
  const stream = message.compressedText.stream().pipeThrough(new DecompressionStream('gzip'));
  return {...message, text:await new Response(stream).json(), compressedText:undefined};
}

export function matchesHistory(messages: ChatMessage[] | undefined, query: string): boolean {
  return !!messages?.some(message => {
    let text = searchable.get(message);
    if (text === undefined) {
      text = [message.text, ...(message.phases ?? []).map(phase => phase.text), ...(message.refs ?? []).map(ref => ref.name),
        ...(message.tools ?? []).map(tool => tool.name)].join('\n').toLowerCase();
      searchable.set(message, text);
    }
    return text.includes(query);
  });
}
