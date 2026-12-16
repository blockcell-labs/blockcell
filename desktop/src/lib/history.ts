import type { SessionMessage } from './api';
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

export function historyMessages(id: string, messages: SessionMessage[]): ChatMessage[] {
  const rows: ChatMessage[] = [];
  const pending = new Map<string, ToolCall>();
  let group: ChatMessage | undefined;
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
    const base = { id: `${id}-m${index}`, time: '', text };
    if (message.role === 'user') {
      group = undefined;
      const paths = Array.isArray(message.media) ? message.media.filter((path): path is string =>
        typeof path === 'string' && validPath(path)).slice(0, 8) : [];
      const refs = [...new Set(paths)].map(path => ({ id: path, path, kind: 'file' as const,
        icon: 'i-clip', name: path.split('/').pop()! }));
      if (text.trim() || refs.length) rows.push({ ...base, role: 'user', refs });
      continue;
    }
    if (message.role !== 'assistant') continue;
    const tools: ToolCall[] = [];
    for (const entry of Array.isArray(message.tool_calls) ? message.tool_calls : []) {
      const start = decodeTool({ type: 'tool_call_start', step: index, call_id: entry?.id,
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
      group = { ...base, role: 'assistant', meta: '历史消息', tools };
      rows.push(group);
    } else {
      group.tools?.push(...tools);
      if (text.trim()) group.text = [group.text, text].filter(Boolean).join('\n\n');
    }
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

export function matchesHistory(messages: ChatMessage[] | undefined, query: string): boolean {
  return !!messages?.some(message => {
    let text = searchable.get(message);
    if (text === undefined) {
      text = [message.text, ...(message.refs ?? []).map(ref => ref.name),
        ...(message.tools ?? []).map(tool => tool.name)].join('\n').toLowerCase();
      searchable.set(message, text);
    }
    return text.includes(query);
  });
}
