import type { ChatRequest, ConnState, Gateway, GatewayEvent } from './types';
import { decodeCodingTeam, type ConversationEvent } from './web-run-state';

import { isTauri } from './tauri';
import { decodeTool } from './tool-events';
import { artifactPath } from './artifacts';
import { decodeApproval, redact } from './approval';

export function hasGatewayTarget(): boolean {
  return isTauri() || window.__BLOCKCELL__ !== undefined || new URLSearchParams(location.search).has('gw');
}

type Target = { url: string; token: string; mcpKey?: string };

export type BootStage = 'init' | 'check' | 'spawn' | 'health' | 'socket' | 'prepare';

export async function resolveGatewayTarget(progress?: (stage: 'spawn' | 'health') => void): Promise<Target> {
  const native = isTauri();
  let config = window.__BLOCKCELL__;
  if (native) {
    const { Channel, invoke } = await import('@tauri-apps/api/core');
    config = await invoke<NonNullable<Window['__BLOCKCELL__']>>('ensure_gateway', {
      progress: new Channel<'spawn' | 'health'>(progress),
    });
  }
  if (native || config !== undefined) {
    if (config?.error) throw new Error(config.error);
    if (!config?.wsUrl || !/^wss?:\/\//i.test(config.wsUrl)) throw new Error('网关地址不合法');
    return { url: new URL(config.wsUrl).href, token: config.token ?? '', ...(native && config.mcpKey ? { mcpKey: config.mcpKey } : {}) };
  }
  const params = new URLSearchParams(location.search);
  const port = params.get('gw') ?? '';
  const token = params.get('token') ?? '';
  if (port === 'same' && ['http:', 'https:'].includes(location.protocol)) {
    const protocol = location.protocol === 'https:' ? 'wss:' : 'ws:';
    return { url: `${protocol}//${location.host}/v1/ws`, token };
  }
  if (!/^\d+$/.test(port) || Number(port) < 1 || Number(port) > 65535) throw new Error('网关端口不合法');
  return { url: `ws://127.0.0.1:${Number(port)}/v1/ws`, token };
}

/**
 * 网关只认两种鉴权：`Authorization: Bearer <token>`（浏览器里设不了）和
 * WebSocket 子协议 `blockcell-auth.<hex(token)>`。见
 * bin/blockcell/src/commands/gateway/websocket.rs::token_from_websocket_protocol。
 * 用 query 传 token 网关是不看的，所以这里必须走子协议。
 */
function authProtocol(token: string): string {
  if (!token) return '';
  const bytes = new TextEncoder().encode(token);
  let hex = '';
  for (const byte of bytes) hex += byte.toString(16).padStart(2, '0');
  return `blockcell-auth.${hex}`;
}

/** 探活：ws://h:p/v1/ws → http://h:p/v1/health，顺带把 health 的 JSON 带回来 */
export async function probeGateway(
  wsUrl: string,
  signal: AbortSignal,
  timeoutMs = 3000,
): Promise<{ ok: boolean; health: GatewayHealth | null }> {
  let health: string;
  try {
    const url = new URL(wsUrl);
    url.protocol = url.protocol === 'wss:' ? 'https:' : 'http:';
    url.pathname = '/v1/health';
    url.search = '';
    health = url.toString();
  } catch {
    return { ok: false, health: null };
  }
  const controller = new AbortController();
  const abort = () => controller.abort();
  signal.addEventListener('abort', abort, { once: true });
  const timer = window.setTimeout(abort, timeoutMs);
  try {
    const res = await fetch(health, { signal: controller.signal });
    if (res.status === 401 || res.status === 403) throw new Error('网关鉴权失败');
    if (!res.ok) return { ok: false, health: null };
    const body = (await res.json().catch(() => null)) as GatewayHealth | null;
    return { ok: body?.status === 'ok', health: body };
  } catch (error) {
    if (controller.signal.aborted) throw new Error('网关健康检查超时');
    if (error instanceof Error && error.message === '网关鉴权失败') throw error;
    return { ok: false, health: null };
  } finally {
    signal.removeEventListener('abort', abort);
    window.clearTimeout(timer);
  }
}

/** GET /v1/health 的字段（bin/blockcell/src/commands/gateway.rs::handle_health） */
export interface GatewayHealth {
  needs_model_setup?: boolean;
  conversation_watch?: number;
  status?: string;
  model?: string;
  uptime_secs?: number;
  version?: string;
}

type Listener<T> = (value: T) => void;

export class WsGateway implements Gateway {
  conversation?: (frame: ConversationEvent) => void;
  readonly kind = 'ws' as const;
  state: ConnState = 'connecting';

  private socket: WebSocket | null = null;
  private readonly turns = new Map<string,string>();
  private handshake: number | null = null;
  private readonly eventListeners = new Set<Listener<GatewayEvent>>();
  private readonly stateListeners = new Set<Listener<ConnState>>();
  private closedByUser = false;
  private attempt = 0;
  private retryTimer: number | null = null;
  /** 最近一次失败的可读原因，store 用它给出可操作提示 */
  lastError = '';
  retrying = false;

  constructor(private target: Target, private readonly refresh: () => Promise<Target>) {}

  connect(): void {
    if (this.socket || this.retryTimer !== null || this.closedByUser) return;
    this.open();
  }

  private clearHandshake(): void {
    if (this.handshake !== null) window.clearTimeout(this.handshake);
    this.handshake = null;
  }

  private open(): void {
    let socket: WebSocket;
    try {
      const auth = authProtocol(this.target.token);
      socket = new WebSocket(this.target.url, auth ? [auth] : []);
    } catch {
      this.scheduleRetry();
      return;
    }
    this.socket = socket;
    let openedAt: number | undefined;
    this.handshake = window.setTimeout(() => {
      if (socket !== this.socket) return;
      this.socket = null;
      this.clearHandshake();
      socket.close();
      this.scheduleRetry('连接超时');
    }, 10000);

    socket.addEventListener('open', () => {
      if (socket !== this.socket) return;
      this.clearHandshake();
      this.lastError = '';
      this.retrying = false;
      openedAt = Date.now();
      this.setState('ready');
    });
    socket.addEventListener('message', (ev) => {
      if (socket !== this.socket || typeof ev.data !== 'string') return;
      const parsed = parseEvent(ev.data,this.turns,this.conversation);
      if (parsed) this.eventListeners.forEach((cb) => cb(parsed));
    });
    socket.addEventListener('close', (ev) => {
      if (socket !== this.socket) return;
      this.clearHandshake();
      this.socket = null;
      this.turns.clear();
      if (this.closedByUser) return;
      if (openedAt !== undefined && Date.now() - openedAt >= 10000) this.attempt = 0;
      // 4401 = token 不对。重连没有意义，直接停在错误态让人看到。
      if (ev.code === 4401) {
        this.retrying = false;
        this.lastError = '鉴权失败（4401）：请检查网关令牌';
        this.setState('error');
        return;
      }
      this.scheduleRetry();
    });
  }

  private scheduleRetry(reason = '连接已断开'): void {
    if (this.closedByUser) return;
    const delays = [1600, 3200, 6400, 8000];
    const delay = delays[this.attempt++];
    this.retrying = !!delay;
    this.lastError = delay ? `${reason}，将自动重连` : `${reason}，请手动重试`;
    this.setState('error');
    if (!delay) return;
    this.retryTimer = window.setTimeout(async () => {
      if (this.retryTimer !== null) window.clearTimeout(this.retryTimer);
      this.retryTimer = null;
      if (this.closedByUser) return;
      try {
        this.target = await this.refresh();
        if (!this.closedByUser) this.open();
      } catch {
        this.scheduleRetry('网关暂不可用');
      }
    }, delay);
  }

  disconnect(): void {
    this.closedByUser = true;
    this.clearHandshake();
    if (this.retryTimer !== null) window.clearTimeout(this.retryTimer);
    this.retryTimer = null;
    this.eventListeners.clear();
    this.stateListeners.clear();
    const socket = this.socket;
    this.socket = null;
    socket?.close();
  }

  get canSend(): boolean {
    return this.state === 'ready' && this.socket?.readyState === WebSocket.OPEN;
  }

  private send(payload: unknown): void {
    if (this.socket?.readyState !== WebSocket.OPEN) return;
    this.socket.send(JSON.stringify(payload));
  }

  watch(agent_id:string, chat_id:string) {
    this.send({type:'conversation_watch',agent_id,chat_id});
  }

  control(agent_id:string, chat_id:string, run_id:string, action:'stop'|'allow'|'deny', request_id?:string) {
    this.send({type:'conversation_control',agent_id,chat_id,run_id,action,request_id});
  }

  chat(req: ChatRequest): void {
    const turn = Array.from(crypto.getRandomValues(new Uint8Array(16)), byte => byte.toString(16).padStart(2,'0')).join('');
    this.turns.set(JSON.stringify([req.agentId || 'default',req.chatId]),turn);
    const knowledge = req.refs?.flatMap(ref => ref.kind === 'knowledge' ? [{kind: ref.scope, path: ref.path}] : []);
    const media = req.refs?.flatMap(ref => ref.kind === 'file' && ref.path ? [ref.path] : []);
    this.send({
      type: 'chat',
      desktop_run: turn,
      chat_id: req.chatId,
      agent_id: req.agentId,
      content: composeContent(req),
      ...(req.planOnly ? { execution_mode: 'plan_only' } : {}),
      ...(req.pluginProjects && !req.planOnly && !req.projectTicket ? { plugin_projects: 1 } : {}),
      ...(!req.projectTicket && !req.content.trimStart().startsWith('/') ? { chat_ui: 1, chat_ui_max: 3, chat_ui_focus:req.chartFocus } : {}),
      ...(req.projectTicket ? { project_ticket: req.projectTicket } : {}),
      ...(req.modelSelection ? { model_selection: req.modelSelection } : {}),
      ...(req.disabledMcpServers?.length ? { disabled_mcp_servers: req.disabledMcpServers } : {}),
      ...(req.team ? { team: req.team } : {}),
      ...(media?.length ? { media } : {}),
      ...(knowledge?.length ? { knowledge } : {}),
      ...(!req.planOnly && (knowledge?.length || /知识库|knowledge base/i.test(req.content)) ? { knowledge_save: true } : {}),
    });
  }

  cancel(chatId: string, agentId: string): void {
    this.send({ type: 'cancel', chat_id: chatId, agent_id: agentId });
  }

  setPermission(agentId: string, chatId: string, changeId: string, full: boolean, requestId?: string): void {
    this.send({ type: 'set_permission', agent_id: agentId, chat_id: chatId, change_id: changeId,
      mode: full ? 'full_access' : 'default', request_id: requestId });
  }

  resetConnection(): void {
    this.socket?.close();
  }

  confirm(requestId: string, approved: boolean): void {
    this.send({
      type: 'confirm_response',
      request_id: requestId,
      approved,
      scope: 'once',
    });
  }

  onEvent(cb: Listener<GatewayEvent>): () => void {
    this.eventListeners.add(cb);
    return () => this.eventListeners.delete(cb);
  }

  onState(cb: Listener<ConnState>): () => void {
    this.stateListeners.add(cb);
    return () => this.stateListeners.delete(cb);
  }

  private setState(next: ConnState): void {
    if (this.state === next && next !== 'error') return;
    this.state = next;
    this.stateListeners.forEach((cb) => cb(next));
  }
}

/** 把上下文引用拼进消息正文：网关侧只看到文本，引用不产生额外协议。 */
function composeContent(req: ChatRequest): string {
  if (!req.refs?.length) return req.content;
  const refs = req.refs.filter(ref => ref.kind !== 'file' && ref.kind !== 'knowledge').map(ref => `@${ref.kind}:${ref.name}`).join(' ');
  return refs ? `${req.content}\n\n[引用] ${refs}` : req.content;
}

/** 宽容解析：字段名在网关演进中变过，读多个候选而不是直接丢弃。 */
function parseEvent(raw: string, turns:Map<string,string>, conversation?: (frame:ConversationEvent)=>void): GatewayEvent | null {
  let data: Record<string, unknown>;
  try {
    data = JSON.parse(raw) as Record<string, unknown>;
  } catch {
    return null;
  }
  if (!data || typeof data !== 'object') return null;
  if (data.type === 'conversation_changed' || data.type === 'conversation_snapshot' || data.type === 'conversation_result') {
    conversation?.(data as ConversationEvent);
    return null;
  }
  const key = JSON.stringify([data.agent_id || 'default',data.chat_id]);
  if (data.desktop_run && turns.get(key) !== data.desktop_run) return null;
  if (data.type === 'error' || data.type === 'turn_stopped' || (data.type === 'message_done' && !data.background_delivery)) turns.delete(key);
  const event = decodeEvent(data);
  return event && { ...event, agentId: str(data.agent_id) };
}

function decodeEvent(data: Record<string, unknown>): GatewayEvent | null {
  const type = data.type;
  if (type === 'skills_updated') return { type };
  const chatId = str(data.chat_id) ?? str(data.client_chat_id);
  if (!chatId) return null;

  switch (type) {
    case 'trajectory_changed':
      if (!str(data.agent_id) || typeof data.seq !== 'number' || !Number.isSafeInteger(data.seq) || data.seq <= 0) return null;
      return {type, chatId, seq:data.seq, turn:str(data.turn_id)};
    case 'coding_team': {
      const coding_team = decodeCodingTeam(data.coding_team);
      const seq = data.seq;
      if (!coding_team || !str(data.agent_id) || data.web_run ||
          (seq !== undefined && (typeof seq !== 'number' || !Number.isSafeInteger(seq) || seq < 1))) return null;
      return { type, chatId, coding_team, seq };
    }
    case 'permission_state':
      return { type, chatId, changeId: str(data.change_id) ?? '', mode: str(data.mode), error: str(data.error),
        approved: Array.isArray(data.approved) ? data.approved.filter(item => typeof item === 'string') : [] };
    case 'token':
      return { type: 'token', chatId, delta: str(data.delta) ?? str(data.content) ?? str(data.text) ?? '' };
    case 'stream_reset':
      return data.background_delivery || data.task_id ? null : { type, chatId };
    case 'knowledge_draft': {
      const draft = data.draft as Record<string, unknown> | null;
      if (!str(data.agent_id)?.trim() || typeof draft?.path !== 'string' || typeof draft.text !== 'string' ||
          !/\.md$/i.test(draft.path) || !draft.text.trim() || draft.revision !== undefined) return null;
      return {type, chatId, draft:{path:draft.path, text:draft.text}};
    }
    case 'knowledge_sources':
      if (!str(data.agent_id)?.trim() || !Array.isArray(data.sources)) return null;
      return { type, chatId, sources: data.sources.slice(0, 8).flatMap(item => {
        const path = str(item?.path);
        if (!path || !/\.md$/i.test(path) || path.split('/').some(part => !part || part.startsWith('.'))) return [];
        return [{path, line: Number.isSafeInteger(item.line) && item.line > 0 ? item.line : 1, title: str(item.title)}];
      }) };
    case 'plugin_check': {
      const { draft, request_id: requestId, turn } = data;
      if (!str(data.agent_id) || !data.desktop_run || typeof draft !== 'string' || typeof requestId !== 'string' || typeof turn !== 'string') return null;
      return { type, chatId, draft, requestId, turn };
    }
    case 'work_summary':
      if (!str(data.agent_id)?.trim() || typeof data.summary !== 'string' || data.summary.length > 4096) return null;
      return { type, chatId, summary: redact(data.summary.replace(/[\x00-\x09\x0b-\x1f\u202a-\u202e\u2066-\u2069]/g, '')).trim() };
    case 'message_done':
      if (data.background_delivery === true && data.delivery_kind === 'cron' && data.cron_kind === 'reminder') {
        return { type: 'cron_inbox_changed' };
      }
      if (data.background_delivery === true) return null;
      return { type: 'message_done', chatId, meta: str(data.meta), content: str(data.content) };
    case 'turn_stopped':
      return {type,chatId};
    case 'error':
      return { type: 'error', chatId, message: str(data.message) ?? '未知错误' };
    case 'confirm_request':
      return { type: 'confirm_request', chatId, ...decodeApproval(data) };
    case 'confirm_expired':
      return { type: 'confirm_expired', chatId, requestId: str(data.request_id) ?? '', approved:typeof data.approved === 'boolean' ? data.approved : undefined };
    case 'artifact_start':
    case 'artifact_delta':
    case 'artifact_ready':
    case 'artifact_cancelled': {
      const id = str(data.draft_id);
      if (!str(data.agent_id)?.trim() || !id || id.length > 128) return null;
      if (type === 'artifact_cancelled') return { type, chatId, id };
      if (type === 'artifact_start') {
        const raw = str(data.path);
        if (!raw || raw.length > 512 || /^[\/]|\\|password|secret|token|api[-_]?key|credential|private_key|cookie/i.test(raw)) return null;
        const path = artifactPath(raw);
        return path ? { type, chatId, id, path } : null;
      }
      const seq = typeof data.seq === 'number' && Number.isSafeInteger(data.seq) && data.seq >= 0 ? data.seq : undefined;
      if (type === 'artifact_ready') return { type, chatId, id, seq, callId: str(data.call_id), truncated: data.truncated === true };
      const delta = str(data.delta);
      return delta && delta.length <= 32768 && seq !== undefined ? { type, chatId, id, seq, delta } : null;
    }
    case 'activity_end':
      return { type: 'activity_end', chatId, id: str(data.activity_id) ?? '' };
    case 'activity_start':
    case 'activity_update': {
      const id = str(data.activity_id);
      if (!id || id.length > 128 || (data.tool !== 'write_file' && data.tool !== 'edit_file' && data.tool !== 'apply_patch')) return null;
      const lines = Array.isArray(data.lines) ? data.lines.slice(-5).map(line => redact((str(line) ?? '').slice(0, 520).replace(/[\r\n]/g, ' '))) : [];
      return { type, chatId, activity: { id, tool: data.tool, lines,
        filename: str(data.filename)?.split(/[\\/]/).pop()?.slice(0, 100),
        count: typeof data.count === 'number' && Number.isSafeInteger(data.count) ? Math.max(0, data.count) : 0 } };
    }
    case 'session_bound':
      return {
        type: 'session_bound',
        clientChatId: str(data.client_chat_id) ?? chatId,
        chatId: str(data.chat_id) ?? chatId,
      };
    case 'tool_call_start':
    case 'tool_call_result': {
      const tool = decodeTool(data);
      return tool ? { type: 'tool_update', chatId, tool } : null;
    }
    case 'agent_progress': {
      const taskId = str(data.task_id);
      const { total_tokens: totalTokens, total_tools: totalTools } = data;
      if (!taskId || typeof totalTokens !== 'number' || typeof totalTools !== 'number' ||
          !Number.isSafeInteger(totalTokens) || !Number.isSafeInteger(totalTools) || totalTokens < 0 || totalTools < 0) return null;
      return { type, chatId, taskId, totalTokens, totalTools };
    }
    case 'agent_stage':
      if (typeof data.percent !== 'number' || data.percent < 0 || data.percent > 100) return null;
      return {
        type: 'agent_stage',
        chatId,
        taskId: str(data.task_id),
        stage: str(data.stage)?.slice(0, 160) ?? '',
        percent: data.percent,
      };
    default:
      return null;
  }
}

function str(v: unknown): string | undefined {
  return typeof v === 'string' && v.length > 0 ? v : undefined;
}
