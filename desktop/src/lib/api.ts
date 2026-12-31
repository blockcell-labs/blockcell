/**
 * 网关 HTTP 客户端。
 *
 * 只有三件事要小心：
 *  1. 地址与 token 来自原生网关管理器或浏览器联调参数；
 *     绝不按页面 host 猜。
 *  2. 鉴权走 `Authorization: Bearer`。WS 走子协议，HTTP 走头 —— 两条路不能混。
 *  3. 网关的错误响应是 `{error: "..."}` 或 `{status:"error",message:"..."}`，
 *     统一拍平成 `ApiError.message`，视图层只认这一个字段。
 */

export class ApiError extends Error {
  readonly status: number;

  constructor(status: number, message: string) {
    super(message);
    this.name = 'ApiError';
    this.status = status;
  }
}

let endpoint: { base: string; token: string; mcpKey?: string } | null = null;
const pending = new Set<AbortController>();

export function resetApi(): void {
  endpoint = null;
  for (const controller of pending) controller.abort();
  pending.clear();
}

export function configureApi(base: string, token: string, mcpKey?: string): void {
  if (endpoint?.base !== base || endpoint.token !== token || endpoint.mcpKey !== mcpKey) resetApi();
  endpoint = { base: base.replace(/\/$/, ''), token, mcpKey };
}

export async function desktopMcp<T>(action: string, body: Record<string, unknown> = {}): Promise<T> {
  if (!endpoint?.mcpKey || !/^http:\/\/127\.0\.0\.1:\d+$/.test(endpoint.base)) throw new Error('请使用新版 Desktop 本地网关管理 MCP 服务。');
  const result = await api<T & {error?: string}>('/v1/desktop/mcp', {
    method: 'POST', body: { ...body, action, key: endpoint.mcpKey }, timeoutMs: action === 'test' ? 70000 : 15000,
  });
  if (result.error) throw new Error(result.error);
  if (action === 'list' && (!('invalid' in result) || !('expected' in result))) {
    throw new Error('本地网关版本较旧，请完全退出 Desktop 并重新启动。');
  }
  return result;
}

export function apiReady(): boolean {
  return endpoint !== null;
}

export async function desktopWeb<T>(action:string, fields:Record<string,unknown> = {}):Promise<T> {
  if (!endpoint?.mcpKey || !/^http:\/\/127\.0\.0\.1:\d+$/.test(endpoint.base)) throw new Error('请在 Desktop 主窗口连接本机网关后管理远程访问。');
  const result = await api<T & {error?:string}>('/v1/desktop/web',{
    method:'POST', body:{...fields,action,key:endpoint.mcpKey}, timeoutMs:15000,
  });
  if (result.error) throw new Error(result.error);
  return result;
}

export interface RequestOptions {
  method?: 'GET' | 'POST' | 'PUT' | 'DELETE';
  body?: unknown;
  /** 默认 8s；文件读写这类给长一点 */
  timeoutMs?: number;
  signal?: AbortSignal;
}

async function request<T>(path: string, options: RequestOptions, consume: (response: Response) => Promise<T>): Promise<T> {
  if (!endpoint) throw new ApiError(0, '未连接网关');
  const controller = new AbortController();
  pending.add(controller);
  const abort = () => controller.abort();
  let timedOut = false;
  const timeout = window.setTimeout(() => { timedOut = true; abort(); }, options.timeoutMs ?? 8000);
  if (options.signal?.aborted) abort();
  else options.signal?.addEventListener('abort', abort, { once: true });
  try {
    const response = await fetch(`${endpoint.base}${path}`, {
      ...(path.startsWith('/v1/desktop/') ? { redirect: 'error' as const, cache: 'no-store' as const } : {}),
      method: options.method ?? 'GET',
      headers: {
        Authorization: `Bearer ${endpoint.token}`,
        ...(options.body === undefined ? {} : { 'Content-Type': 'application/json' }),
      },
      body: options.body === undefined ? undefined : JSON.stringify(options.body),
      signal: controller.signal,
    });
    controller.signal.throwIfAborted();
    if (!response.ok) throw await toError(response);
    const result = await consume(response);
    controller.signal.throwIfAborted();
    return result;
  } catch (error) {
    if (controller.signal.aborted) throw new ApiError(0, timedOut ? '网关响应超时' : '请求已取消');
    if (error instanceof ApiError) throw error;
    throw new ApiError(0, error instanceof Error ? error.message : '网络错误');
  } finally {
    pending.delete(controller);
    options.signal?.removeEventListener('abort', abort);
    window.clearTimeout(timeout);
  }
}

async function toError(res: Response): Promise<ApiError> {
  let message = `${res.status} ${res.statusText}`;
  try {
    const text = await res.text();
    if (text) {
      try {
        const body = JSON.parse(text) as { error?: unknown; message?: unknown };
        const detail = body.error ?? body.message;
        if (typeof detail === 'string' && detail.trim()) message = detail;
      } catch {
        message = text.slice(0, 200);
      }
    }
  } catch {
    /* 读不出 body 就用状态码 */
  }
  return new ApiError(res.status, message);
}

export function streamJson(path:string, options:RequestOptions, receive:(event:unknown)=>void) {
  return request(path,options,async response => {
    if (!response.body) throw new ApiError(0,'网关没有返回数据');
    const reader = response.body.getReader();
    const decoder = new TextDecoder();
    let buffer = '';
    try {
      for (;;) {
        const {done,value} = await reader.read();
        buffer += decoder.decode(value,{stream:!done});
        const lines = buffer.split('\n');
        buffer = done ? '' : lines.pop()!;
        for (const line of lines) if (line.trim()) receive(JSON.parse(line));
        if (done) break;
      }
    } finally { await reader.cancel().catch(() => {}); }
  });
}

export async function api<T>(path: string, options: RequestOptions = {}): Promise<T> {
  return request(path, options, async response => {
    if (response.status === 204) return undefined as T;
    const text = await response.text();
    if (!text) return undefined as T;
    try {
      return JSON.parse(text) as T;
    } catch {
      throw new ApiError(response.status, '网关返回了非 JSON 响应');
    }
  });
}

/**
 * 二进制下载。下载地址本身要带 `Authorization` 头，`<a download>` 设不了头，
 * 所以先 fetch 成 Blob 再由前端触发保存。
 */
export async function apiBlob(path: string, options: RequestOptions = {}): Promise<Blob> {
  return request(path, { timeoutMs: 60000, ...options }, response => response.blob());
}

/* ------------------------------------------------------------------ */
/* 类型：只声明桌面端实际用到的字段，其余忽略                            */
/* ------------------------------------------------------------------ */

export interface HealthResponse {
  status: string;
  model: string;
  uptime_secs: number;
  version: string;
}

export interface TaskInfo {
  collaboration?: import('./collaboration').Collaboration;
  id: string;
  label: string;
  task_description: string;
  status: 'queued' | 'running' | 'completed' | 'failed' | 'cancelled';
  created_at: string;
  started_at: string | null;
  completed_at: string | null;
  progress: string | null;
  result: string | null;
  error: string | null;
  origin_channel: string;
  origin_account_id?: string | null;
  origin_chat_id: string;
  agent_id: string | null;
  agent_type: string | null;
  one_shot: boolean;
}

export interface TasksResponse {
  queued: number;
  running: number;
  completed: number;
  failed: number;
  tasks: TaskInfo[];
}

export interface SessionEntry {
  id: string;
  account_id?: string | null;
  legacy_id?: string;
  name: string;
  agent_id: string;
  channel: string;
  chat_id: string;
  message_count: number;
  updated_at: string;
}

export interface SessionsResponse {
  sessions: SessionEntry[];
  total: number;
  next_cursor: string | null;
}

export interface ProviderPreset { name: string; apiType: string; apiBase: string }
export interface ProviderProbe {
  provider: string; model: string; api_type: string; api_base?: string; api_key: string; proxy?: string;
}

export interface SessionMessage {
  id?: string;
  position?: number;
  collaboration_task?: TaskInfo | null;
  role: string;
  content: unknown;
  media?: unknown;
  execution_mode?: string;
  outcome?: string | null;
  tool_calls?: unknown;
  tool_call_id?: string | null;
  reasoning_content?: string | null;
}

export interface SessionDetail {
  generation?: string;
  provisional?: boolean;
  start?: number;
  offset?: number;
  turns?: number[];
  index?: { offset: number; id?: string; question: string; tools?: SessionMessage[] }[];
  session_id: string;
  account_id?: string | null;
  channel: string;
  chat_id: string;
  agent_id: string;
  messages: SessionMessage[];
}

export interface SkillEntry {
  available?: boolean;
  unavailable_reason?: string | null;
  name: string;
  description: string;
  category: string;
  enabled: boolean;
  source: string;
  has_md: boolean;
  has_py: boolean;
  has_rhai: boolean;
  meta?: { triggers?: string[]; tools?: string[]; capabilities?: string[]; requires?: { tools?: string[]; bins?: string[]; env?: string[] } };
}

export interface SkillsResponse {
  count: number;
  skills: SkillEntry[];
}

export interface TogglesResponse {
  skills: Record<string, boolean>;
  tools: Record<string, boolean>;
}

export interface MemoryItem {
  id: string;
  scope: string;
  type: string;
  title: string | null;
  summary: string | null;
  content: string;
  importance: number;
  tags: string[];
  source: string | null;
  channel: string | null;
  created_at: string;
  access_count: number;
}

export interface MemoryEntry {
  item: MemoryItem | {
    id: string; file_id: string; file: string; content: string; source: string;
    scope: 'profile' | 'long_term'; type: string; updated_at: string;
  };
  score?: number;
}

export interface MemoryStats {
  capacity?: Record<'profile' | 'memory', { used: number; limit: number; raw_used?: number; raw_limit?: number }>;
  profile?: number;
  total_active: number;
  short_term: number;
  long_term: number;
  deleted_in_recycle_bin: number;
  vector: {
    backend: string | null;
    enabled: boolean;
    healthy: boolean | null;
    pending_upserts: number;
    pending_deletes: number;
    pending_operations: number;
  };
}

export interface FileEntry {
  name: string;
  path: string;
  is_dir: boolean;
  size: number;
  type: string;
  modified: string;
}

export interface FilesResponse {
  error?: string;
  path: string;
  count: number;
  entries: FileEntry[];
}

export interface CronReminder {
  id: string;
  jobId: string;
  name: string;
  message: string;
  createdAtMs: number;
  unread: boolean;
}

interface CronInboxResponse {
  items: CronReminder[];
  revision: string;
  unchanged?: boolean;
  error?: string;
}

export interface CronPolicy {
  timeoutMinutes: number;
  maxRetries: number;
  fixedDelayMinutes?: number;
}

export interface CronRun {
  retryNumber?: number;
  nextRetryAtMs?: number;
  hasOutput?: boolean;
  scheduledAtMs?: number;
  id: string;
  jobId: string;
  manual: boolean;
  startedAtMs: number;
  durationMs: number;
  status: 'ok' | 'deliveryFailed' | 'error' | 'cancelled' | 'timedOut';
  error?: string | null;
}

export interface CronScheduleInput {
  cron_expr?: string;
  every_seconds?: number;
  at_ms?: number;
}

export interface CronJob {
  policy?: CronPolicy;
  activeRunId?: string;
  startedAtMs?: number;
  cancelling?: boolean;
  requiresReview?: boolean;
  running?: boolean;
  runs?: CronRun[];
  historyError?: string;
  id: string;
  name: string;
  enabled: boolean;
  schedule: {
    kind: 'cron' | 'every' | 'at';
    expr?: string;
    everyMs?: number;
    atMs?: number;
    tz?: string;
    runImmediately?: boolean;
  };
  payload: {
    kind: string;
    message?: string;
    deliver?: boolean;
    channel?: string | null;
    to?: string | null;
    skillName?: string | null;
  };
  state: { nextRunAtMs?: number | null; lastRunAtMs?: number | null; lastStatus?: string | null; lastError?: string; consecutiveFailures?: number };
  createdAtMs: number;
  updatedAtMs: number;
  deleteAfterRun?: boolean;
}

export interface CronResponse {
  error?: string;
  count: number;
  jobs: CronJob[];
}

export interface EvolutionRecord {
  id: string;
  skill_name: string;
  status: string;
  attempt: number;
  created_at: number;
  updated_at: number;
  /**
   * 网关把触发原因存成枚举对象，形如 `{ ManualRequest: { description: "…" } }`。
   * 声明成 unknown 由 adapt.ts 归一成一句话，别当字符串直接用（会渲染成 [object Object]）。
   */
  context?: { trigger?: unknown; reason?: string; session_id?: string };
  patch?: { summary?: string; diff?: string } | null;
  audit?: { passed?: boolean; summary?: string } | null;
}

export interface EvolutionResponse {
  count: number;
  records: EvolutionRecord[];
}

/**
 * 工具进化记录（`/v1/evolution/tool-evolutions`）。
 * 和技能进化是两套东西：这里改的是「工具实现」（生成的 shell/python 脚本），
 * 主键是 `capability_id`，状态枚举也不同（`CoreEvolutionStatus`）。
 */
export interface ToolEvolutionRecord {
  id: string;
  capability_id: string;
  status: string;
  attempt: number;
  max_attempts: number;
  created_at: number;
  updated_at: number;
  description: string;
  artifact_path?: string | null;
  compile_output?: string | null;
  source_code?: string | null;
  validation?: { passed?: boolean; checks?: unknown } | null;
  feedback_history?: { attempt: number; stage?: string; feedback: string }[];
}

export interface ToolEvolutionResponse {
  count: number;
  records: ToolEvolutionRecord[];
}

export interface EvolutionSummary {
  inventory: { builtin_skills: number; user_skills: number; registered_tools: number };
  skill_evolution: { total: number; active: number; completed: number; failed: number };
  tool_evolution: { total: number; active: number; completed: number; failed: number };
}

/** 网关 config 是全量对象，桌面端只读写下面这些路径，其余原样回传 */
export type ConfigDocument = Record<string, unknown> & { readonly _revision: string };

export interface ChannelStatus {
  name: string;
  active: boolean;
  detail: string;
}

/** 通道的一个可编辑字段。secret 的值读回来是 `********`，原样回传表示「不改」 */
export interface ChannelField {
  key: string;
  label: string;
  secret: boolean;
  value: string;
}

/** GET /v1/channels —— 比 /v1/channels/status 多出可编辑字段与启停开关 */
export interface ChannelInfo {
  id: string;
  name: string;
  icon?: string;
  configured: boolean;
  enabled: boolean;
  ownerAgent?: string;
  defaultAccountId?: string;
  accounts?: string[];
  listeners?: string[];
  listenerCount?: number;
  fields: ChannelField[];
}

/** 已注册工具的展示信息，`visibility` 决定它是否出现在模型的可选集里 */
export interface ToolEntry {
  name: string;
  description?: string;
  visibility?: string;
  group?: string;
  order?: number;
}

export interface MarkdownDocument {
  status: string;
  error?: string;
  exists: boolean;
  content: string;
  source: string;
  limit?: number;
}

export interface RawConfigResponse {
  status: string;
  path: string;
  content: string;
  revision: string;
  message?: string;
}

export interface ConfigSaveResult {
  status: 'ok';
  message: string;
  revision: string;
}

function requireRevision(value: unknown): asserts value is string {
  if (typeof value !== 'string' || !value.trim()) {
    throw new Error('缺少有效的配置版本，请重新读取配置');
  }
}

async function writeConfig(
  path: string,
  body: ConfigDocument | { content: string; revision: string },
  timeoutMs?: number,
): Promise<ConfigSaveResult> {
  const result = await api<WriteResult>(path, { method: 'PUT', body, timeoutMs });
  if (result?.status !== 'ok') {
    throw new Error(result?.message || result?.error || '配置保存失败');
  }
  requireRevision(result.revision);
  return { status: 'ok', message: result.message ?? '', revision: result.revision };
}

/** 网关的写接口普遍是「HTTP 200 + status:error」，调用方必须看 status */
export interface WriteResult {
  status?: string;
  message?: string;
  error?: string;
  [key: string]: unknown;
}

/* ------------------------------------------------------------------ */
/* 端点                                                                */
/* ------------------------------------------------------------------ */

function scoped(path: string, agent: string): string {
  return `${path}${path.includes('?') ? '&' : '?'}agent=${encodeURIComponent(agent)}`;
}

interface CronReceipt { status?: string; job_id?: string; error?: string; enabled?: boolean }

export const API = {
  gitMessage: (agent: string, patch: string, route?: { provider: string; model: string }) =>
    api<{ message?: string; error?: string }>(scoped('/v1/git/commit-message', agent), {
      method: 'POST', body: { patch, ...route }, timeoutMs: 50000,
    }),
  health: () => api<HealthResponse>('/v1/health', { timeoutMs: 3000 }),

  tasks: (agent = 'default') => api<TasksResponse>(scoped('/v1/tasks', agent)),
  tokenUsage: (agent: string, query: URLSearchParams, signal: AbortSignal) =>
    api<import('./token-usage').UsageReport>(scoped(`/v1/token-usage?${query}`, agent), { signal }),
  sessionStats: (agent: string, query: URLSearchParams, signal: AbortSignal) =>
    api<import('./token-usage').SessionReport>(scoped(`/v1/session-stats?${query}`, agent), { signal }),
  trajectory: (agent: string, query: URLSearchParams, signal: AbortSignal) =>
    api<{events: import('./trajectory').TraceEvent[]; more: boolean}>(scoped(`/v1/session-trajectory?${query}`, agent), { signal }),
  trajectoryDetail: (agent: string, query: URLSearchParams, signal: AbortSignal) =>
    api<import('./trajectory').TraceEvent>(scoped(`/v1/session-trajectory?${query}`, agent), { signal }),
  webRuns: (agent:string, signal:AbortSignal) => api<{runs:import('./web-run-state').WebReceipt[]}>(scoped('/v1/web-runs',agent),{signal}),
  task: (id: string, agent = 'default') => api<{ task: TaskInfo }>(scoped(`/v1/tasks/${encodeURIComponent(id)}`, agent)),
  cancelTask: (id: string, agent = 'default') =>
    api<{ status: string; task_id: string; error?: string }>(scoped(`/v1/tasks/${encodeURIComponent(id)}/cancel`, agent), { method: 'POST' }),
  deleteTask: (id: string, agent = 'default') =>
    api<{ status: string; task_id: string; error?: string }>(scoped(`/v1/tasks/${encodeURIComponent(id)}`, agent), { method: 'DELETE' }),

  sessions: (limit = 100, agent = 'default') => api<SessionsResponse>(scoped(`/v1/sessions?limit=${limit}`, agent)),
  session: (id: string, agent = 'default', page?: {limit: number; before?: number; signal?: AbortSignal; preview?: boolean; outline?:boolean; generation?: string}) => {
    const query = new URLSearchParams();
    if (page) {
      query.set('limit',String(page.limit));
      query.set('outline','false');
      if (page.preview) query.set('preview','true');
      if (page.before !== undefined) query.set('before',String(page.before));
      if (page.generation) query.set('generation',page.generation);
    }
    const path = `/v1/sessions/${encodeURIComponent(id)}${page?.outline?'/outline':''}${page?'?'+query:''}`;
    return api<SessionDetail>(scoped(path,agent), {timeoutMs:page?.before===undefined?60000:15000,signal:page?.signal});
  },
  renameSession: (id: string, name: string, agent = 'default') =>
    api<{ status: string }>(scoped(`/v1/sessions/${encodeURIComponent(id)}/rename`, agent), {
      method: 'PUT',
      body: { name },
    }),
  deleteSession: (id: string, agent = 'default') =>
    api<{ status: string }>(scoped(`/v1/sessions/${encodeURIComponent(id)}`, agent), { method: 'DELETE' }),

  skills: () => api<SkillsResponse>('/v1/skills'),
  deleteSkill: (name: string) =>
    api<{ status: string }>(`/v1/skills/${encodeURIComponent(name)}`, { method: 'DELETE' }),
  hubSkills: (q = '') => api<{ skills: unknown[] }>(`/v1/hub/skills?q=${encodeURIComponent(q)}`),
  installHubSkill: (name: string) =>
    api<{ status: string }>(`/v1/hub/skills/${encodeURIComponent(name)}/install`, { method: 'POST' }),

  toggles: () => api<TogglesResponse>('/v1/toggles'),
  setToggle: (category: 'skills' | 'tools', name: string, enabled: boolean) =>
    api<{ status: string }>('/v1/toggles', {
      method: 'PUT',
      body: { category, name, enabled },
    }),

  memory: (params: { q?: string; offset?: number; agent?: string } = {}) => {
    const search = new URLSearchParams();
    if (params.q) search.set('q', params.q);
    if (params.offset) search.set('offset', String(params.offset));
    // 不传 agent 时网关用隐式 default，传了才走 agent 独立记忆库
    if (params.agent) search.set('agent', params.agent);
    search.set('limit', '200');
    search.set('center', 'true');
    return api<MemoryEntry[] | { entries: MemoryEntry[]; stats: MemoryStats; next_offset?: number | null } | { error: string }>(`/v1/memory?${search.toString()}`);
  },
  reviewMemory: (body: { id: string; file: string; expected: string; action: 'confirm' | 'correct' | 'forget' | 'merge'; content?: string; other?: { id: string; expected: string } }, agent: string) =>
    api<WriteResult>(scoped('/v1/memory/review', agent), { method: 'POST', body }),
  memoryStats: (agent?: string) =>
    api<MemoryStats>(`/v1/memory/stats?center=true${agent ? `&agent=${encodeURIComponent(agent)}` : ''}`),
  deleteMemory: (id: string, agent = 'default') =>
    api<WriteResult>(scoped(`/v1/memory/${encodeURIComponent(id)}`, agent), { method: 'DELETE' }),

  files: (path = '.', agent = 'default') => api<FilesResponse>(scoped(`/v1/files?path=${encodeURIComponent(path)}`, agent)),
  preview: <T>(agent: string, body: unknown, signal: AbortSignal) =>
    api<T>(scoped('/v1/files/preview', agent), { method: 'POST', body, signal, timeoutMs: 35000 }),
  previewBytes: (agent: string, body: unknown, signal: AbortSignal) =>
    request(scoped('/v1/files/preview', agent), { method: 'POST', body, signal, timeoutMs: 35000 }, async response => {
      if (response.headers.get('Content-Type') !== 'application/octet-stream') throw new Error('文件响应格式不匹配');
      return new Uint8Array(await response.arrayBuffer());
    }),
  fileContent: (path: string, agent = 'default', signal?: AbortSignal) =>
    api<{ path: string; encoding: string; content: string; mime_type: string }>(
      scoped(`/v1/files/content?path=${encodeURIComponent(path)}`, agent), { timeoutMs: 15000, signal }),
  uploadFile: (path: string, content: string, agent: string, signal?: AbortSignal) =>
    api<{ status: string; path: string; error?: string }>(scoped('/v1/files/upload', agent), {
      method: 'POST',
      body: { path, content, encoding: 'base64', create_only: true },
      signal,
      timeoutMs: 30000,
    }),
  fileBlob: (path: string, agent = 'default') =>
    apiBlob(scoped(`/v1/files/download?path=${encodeURIComponent(path)}`, agent)),

  cron: (agent: string) => api<CronResponse>(scoped('/v1/cron', agent)),
  cronSkills: (agent: string, signal: AbortSignal) => api<SkillsResponse & {error?:string}>(scoped('/v1/skills', agent), {signal}),
  cronOutput: (agent: string, jobId: string, runId: string, signal: AbortSignal) =>
    api<{output?: string; error?: string}>(scoped(`/v1/cron/${encodeURIComponent(jobId)}/runs/${encodeURIComponent(runId)}`, agent), {signal}),
  cronInbox: (agent: string, revision?: string) => api<CronInboxResponse>(scoped('/v1/cron/inbox', agent) +
    (revision === undefined ? '' : `&revision=${encodeURIComponent(revision)}`)),
  readCronReminders: (agent: string, ids: string[]) => api<CronInboxResponse>(scoped('/v1/cron/inbox', agent), {
    method: 'PUT', body: {ids},
  }),
  createCron: (body: {
    policy?: CronPolicy;
    kind?: 'agent' | 'script';
    skill_name?: string;
    name: string;
    message: string;
    cron_expr?: string;
    every_seconds?: number;
    at_ms?: number;
    deliver?: boolean;
  }, agent: string) => api<CronReceipt>(scoped('/v1/cron', agent), { method: 'POST', body }),
  editCron: (id: string, body: {name: string; message: string; expected_updated_at_ms: number; schedule?: CronScheduleInput; policy?: CronPolicy}, agent: string) =>
    api<CronReceipt>(scoped(`/v1/cron/${encodeURIComponent(id)}`, agent), {method:'PUT', body}),
  controlCron: (id: string, body: {cancel_run_id:string} | {retry_at_ms:number}, agent: string) =>
    api<CronReceipt>(scoped(`/v1/cron/${encodeURIComponent(id)}`, agent), {method:'PUT', body}),
  setCronEnabled: (id: string, enabled: boolean, agent: string) =>
    api<CronReceipt>(scoped(`/v1/cron/${encodeURIComponent(id)}`, agent), {
      method: 'PUT',
      body: { enabled },
    }),
  deleteCron: (id: string, agent: string) =>
    api<CronReceipt>(scoped(`/v1/cron/${encodeURIComponent(id)}`, agent), { method: 'DELETE' }),
  runCron: (id: string, agent: string) =>
    api<CronReceipt>(scoped(`/v1/cron/${encodeURIComponent(id)}/run`, agent), { method: 'POST' }),

  evolution: () => api<EvolutionResponse>('/v1/evolution'),
  toolEvolutions: () => api<ToolEvolutionResponse>('/v1/evolution/tool-evolutions'),
  evolutionSummary: () => api<EvolutionSummary>('/v1/evolution/summary'),
  // 网关这两个字段都是必填（缺一个就是 422），别传空 body
  triggerEvolution: (body: { skill_name: string; description: string }) =>
    api<{ status?: string; error?: string }>('/v1/evolution/trigger', { method: 'POST', body }),
  stopEvolution: (id: string) =>
    api<{ status: string }>(`/v1/evolution/${encodeURIComponent(id)}/stop`, { method: 'POST' }),
  resumeEvolution: (id: string) =>
    api<{ status: string }>(`/v1/evolution/${encodeURIComponent(id)}/resume`, { method: 'POST' }),
  deleteEvolution: (id: string) =>
    api<{ status: string }>(`/v1/evolution/${encodeURIComponent(id)}`, { method: 'DELETE' }),

  config: async () => {
    const doc = await api<ConfigDocument>('/v1/config');
    requireRevision(doc?._revision);
    return doc;
  },
  saveConfig: async (config: ConfigDocument) => {
    requireRevision(config._revision);
    return writeConfig('/v1/config', config);
  },
  reloadConfig: () => api<{ status: string }>('/v1/config/reload', { method: 'POST' }),
  providerPresets: () => api<ProviderPreset[]>('/v1/config/provider-presets'),
  providerModels: (body: Omit<ProviderProbe, 'model'>, signal: AbortSignal) =>
    api<{ models?: string[]; error?: string }>('/v1/config/provider-models', { method: 'POST', body, signal, timeoutMs: 18000 }),
  poolStatus: (agent: string) => api<{ model_selection: boolean; selection_entries: { provider: string; model: string }[] }>(
    scoped('/v1/pool/status', agent)),
  testProvider: (body: ProviderProbe, signal?: AbortSignal) =>
    api<{ ok?: boolean; status?: string; message?: string; error?: string }>(
      '/v1/config/test-provider',
      { method: 'POST', body, signal, timeoutMs: 30000 },
    ),

  channelsStatus: () => api<{ channels: ChannelStatus[] }>('/v1/channels/status'),
  /** 带可编辑字段的通道清单；secret 字段读回来是掩码 */
  channels: () => api<{ channels: ChannelInfo[] }>('/v1/channels'),
  /**
   * 改通道字段或启停。`fields` 只传要改的键；值为 `********` 时网关跳过（保留原密钥）。
   * 网关写的是 config.json5，通道要重启网关才真正重新连接。
   */
  channelUpdate: (id: string, body: { fields: Record<string, string>; enabled?: boolean }) =>
    api<WriteResult>(`/v1/channels/${encodeURIComponent(id)}`, {
      method: 'PUT',
      body,
      timeoutMs: 15000,
    }),

  tools: () => api<{ tools: ToolEntry[]; count: number }>('/v1/tools'),

  /**
   * 从任意 URL 装一个外部技能（zip 包或 SKILL.md 链接）。
   * 网关会做 SSRF 校验，失败也返回 200 + `{status:"error"}`。
   */
  installSkillExternal: (url: string) =>
    api<WriteResult>('/v1/skills/install-external', {
      method: 'POST',
      body: { url },
      timeoutMs: 120000,
    }),

  /**
   * 新建记忆走 `memory_upsert` 工具，只有 `content` 必填。
   * `scope` 只支持 `short_term`（长期记忆由抽取流程写，不给人手填）。
   */
  createMemory: (body: {
    content: string;
    type?: string;
    title?: string;
    summary?: string;
    tags?: string[];
    importance?: number;
    dedup_key?: string;
    expires_in_days?: number;
    scope?: 'short_term';
  }, agent = 'default') => api<WriteResult>(scoped('/v1/memory', agent), { method: 'POST', body, timeoutMs: 15000 }),

  markdown: (agent: string, body: { path: string; action: 'read' | 'save' | 'convert'; expected?: string; content?: string; raw?: boolean }) =>
    api<MarkdownDocument>(scoped('/v1/files/markdown', agent), { method: 'POST', body, timeoutMs: 20000 }),

  /**
   * 原始 config.json5 文本。`PUT` 只收整篇文本，服务端会先跑
   * `validate_config_for_startup`，校验不过不会落盘。
   */
  configRaw: async () => {
    const snapshot = await api<RawConfigResponse>('/v1/config/raw', { timeoutMs: 15000 });
    if (snapshot?.status !== 'ok' || typeof snapshot.content !== 'string') {
      throw new Error(snapshot?.message || '无法读取原始配置');
    }
    requireRevision(snapshot.revision);
    return snapshot;
  },
  saveConfigRaw: async (content: string, revision: string) => {
    requireRevision(revision);
    return writeConfig('/v1/config/raw', { content, revision }, 20000);
  },

  alerts: () => api<{ rules: unknown[]; count: number }>('/v1/alerts'),
};
