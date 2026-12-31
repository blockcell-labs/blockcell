/**
 * 桌面端与网关之间唯一的契约层。
 *
 * 真实网关事件（bin/blockcell/src/commands/gateway/websocket.rs）：
 *   - 出站 chat / cancel / confirm_response / set_permission
 *   - 入站 token / message_done / error / confirm_request / session_bound
 *     / agent_stage / agent_progress / skills_updated / permission_state
 *     / tool_call_start / tool_call_result
 */

export type ViewId =
  | 'plugins'
  | 'chat'
  | 'tasks'
  | 'evolution'
  | 'skills'
  | 'memory'
  | 'knowledge'
  | 'files'
  | 'cron'
  | 'about'
  | 'settings';

export type ThemeMode = 'dark' | 'light';
export type Density = 'cozy' | 'compact';
export type ConnState = 'connecting' | 'ready' | 'demo' | 'error';

export interface CodeLocation { path: string; line: number; column?: number; message: string }

export interface ToolCall {
  pluginProposal?: import('../plugins/project').PluginProposal;
  work?: { paths?: string[]; target?: string; action?: string; line?: number; end?: number; detail?: string };
  exitCode?: number;
  checkKind?: '测试' | '构建';
  createdLines?: number;
  taskId?: string;
  callId?: string;
  id: string;
  name: string;
  /** 一行的参数摘要，如 query=TSLA 最新行情 */
  args: string;
  /** 人话摘要，折叠态只显示这一行 */
  summary: string;
  status: 'run' | 'ok' | 'fail' | 'rejected' | 'cancelled' | 'unknown';
  changes?: { action: string; path: string }[];
  locations?: CodeLocation[];
  plan?: PlanStep[];
  environment?: string;
  duration?: string;
  /** 展开后的内容（JSON 或纯文本） */
  body: string;
}

export type ApprovalResolution = 'allow' | 'full_access' | 'deny';

export interface Approval {
  requestId: string;
  tool: string;
  why: string;
  command: string;
  title?: string;
  program?: string;
  testTarget?: string;
  details?: string[];
  elevated?: boolean;
  paths?: string[];
  scope: string[];
  hint: string;
  resolution?: ApprovalResolution | 'expired';
}

export interface WorkActivity {
  id: string;
  tool: 'write_file' | 'edit_file' | 'apply_patch';
  filename?: string;
  lines: string[];
  count: number;
}

export interface PlanStep {
  status?: 'pending' | 'in_progress' | 'completed';
  n: string;
  title: string;
  desc: string;
}

export interface ArtifactRef {
  name: string;
  meta: string;
  /** 工作区相对路径；有它才能真的复制/定位，没有就只当展示用 */
  path?: string;
}

export interface ChatMessage {
  traceId?: string;
  planOnly?: boolean;
  coding_team?: import('./web-run-state').CodingTeam;
  codingTeamSeq?: number;
  compressedText?: Blob;
  preview?: { length: number; anchor?: string; question: string };
  history?: { turn: number; offset: number; id?: string; boundary: number; count?: number; generation?: string; remaining?: number };
  historySessionId?: string;
  teamIds?: string[];
  projectTurn?: string;
  pluginDrafts?: string[];
  reviewTurn?: string;
  refs?: ContextRef[];
  id: string;
  role: 'user' | 'assistant';
  text: string;
  time: string;
  meta?: string;
  plan?: PlanStep[];
  tools?: ToolCall[];
  phases?: {after: number; text: string}[];
  approval?: Approval;
  approvalHistory?: Approval[];
  activities?: WorkActivity[];
  workSummary?: string;
  knowledgeSources?: KnowledgeSource[];
  knowledgeDrafts?: KnowledgeDraft[];
  drafts?: ArtifactDraft[];
  startedAt?: number;
  finishedAt?: number;
  lastToolAt?: number;
  artifact?: ArtifactRef;
  /** 被用户停止 */
  stopped?: boolean;
  incomplete?: boolean;
  /** 仍在流式输出 */
  streaming?: boolean;
  /** 失败后的恢复提示 */
  failed?: boolean;
  failureReason?: string;
}

export interface SessionSummary {
  remoteOnly?: boolean;
  id: string;
  notice?: 'unread' | 'failed';
  updatedAt?: number;
  title: string;
  preview: string;
  time: string;
  state: 'run' | 'wait' | 'done';
  /* --- 真实会话补充 --- */
  /** 服务端主键（`sid~ws_xxx`），删除/改名/读历史用它 */
  serverId?: string;
  /** 服务端 chat_id，仅无账号的 WS 会话可用于桌面发送 */
  chatId?: string;
  accountId?: string;
  agent?: string;
  channel?: string;
  count?: number;
  /** 演示数据标记，真实会话为 false */
  demo?: boolean;
}

/** 上下文引用（@ 文件 / 技能 / 智能体，或拖拽进来的文件） */
export type KnowledgeSource = { path: string; line: number; title?: string; number?:number; cited?:boolean };
export type KnowledgeDraft = { path: string; text: string; revision?: string; before?:string; after?:string; changes?:{before:string;after:string}[]; decision?:'saved'|'discarded'|'expired' };

export interface ContextRef {
  id: string;
  name: string;
  path?: string;
  localFile?: File;
  bytes?: number;
  kind: 'file' | 'skill' | 'agent' | 'folder' | 'knowledge';
  scope?: 'all' | 'folder' | 'file';
  icon: string;
}

export interface ArtifactDraft {
  id: string;
  path: string;
  text: string;
  seq: number;
  status: 'writing' | 'ready' | 'failed';
  callId?: string;
  truncated?: boolean;
}

export type DraftEvent = { id: string; chatId: string } & (
  | { type: 'artifact_start'; path: string }
  | { type: 'artifact_delta'; seq: number; delta: string }
  | { type: 'artifact_ready'; callId?: string; seq?: number; truncated: boolean }
  | { type: 'artifact_cancelled' }
);

export type GatewayEvent = { agentId?: string } & (
  | { type: 'coding_team'; chatId: string; coding_team: import('./web-run-state').CodingTeam; seq?:number }
  | { type: 'cron_inbox_changed' }
  | DraftEvent
  | { type: 'permission_state'; chatId: string; changeId: string; mode?: string; error?: string; approved: string[] }
  | { type: 'token'; chatId: string; delta: string }
  | { type: 'stream_reset'; chatId: string }
  | { type: 'work_summary'; chatId: string; summary: string }
  | { type: 'plugin_check'; chatId: string; draft: string; requestId: string; turn: string }
  | { type: 'knowledge_sources'; chatId: string; sources: KnowledgeSource[] }
  | { type: 'knowledge_draft'; chatId: string; draft: KnowledgeDraft }
  /** content 是网关给的整段最终文本（斜杠命令只有这个，没有 token 流） */
  | { type: 'message_done'; chatId: string; meta?: string; content?: string }
  | { type: 'error'; chatId: string; message: string }
  | { type: 'turn_stopped'; chatId: string }
  | ({ type: 'confirm_request'; chatId: string } & Approval)
  | { type: 'confirm_expired'; chatId: string; requestId: string; approved?:boolean }
  | { type: 'activity_start' | 'activity_update'; chatId: string; activity: WorkActivity }
  | { type: 'activity_end'; chatId: string; id: string }
  | { type: 'session_bound'; clientChatId: string; chatId: string }
  | { type: 'trajectory_changed'; chatId: string; seq: number; turn?: string }
  | { type: 'agent_stage'; chatId: string; taskId?: string; stage: string; percent: number }
  | { type: 'agent_progress'; chatId: string; taskId: string; totalTokens: number; totalTools: number }
  | { type: 'tool_update'; chatId: string; tool: ToolCall }
  | { type: 'skills_updated' }
  | { type: 'plan'; chatId: string; steps: PlanStep[] }
  | { type: 'tool_call_started'; chatId: string; tool: ToolCall }
  | {
      type: 'tool_call_finished';
      chatId: string;
      id: string;
      status: 'ok' | 'fail';
      duration?: string;
      body?: string;
      summary?: string;
    }
);

export interface ModelSelection { provider: string; model: string }

export interface ChatRequest {
  planOnly?: boolean;
  pluginProjects?: boolean;
  chartFocus?: import('./chat-ui').ChartFocus;
  disabledMcpServers?: string[];
  team?: import('./team').TeamRequest;
  projectTicket?: string;
  modelSelection?: ModelSelection;
  chatId: string;
  content: string;
  agentId?: string;
  /** 引用的文件/技能，桌面端在发送前已展开成文本提示 */
  refs?: ContextRef[];
}

export interface Gateway {
  readonly kind: 'ws' | 'mock';
  readonly state: ConnState;
  connect(): void;
  disconnect(): void;
  chat(req: ChatRequest): void;
  cancel(chatId: string, agentId: string): void;
  confirm(requestId: string, approved: boolean): void;
  onEvent(cb: (e: GatewayEvent) => void): () => void;
  onState(cb: (s: ConnState) => void): () => void;
}

declare global {
  interface Window {
    /** 浏览器联调配置；原生窗口通过 ensure_gateway 取得相同结构。 */
    __BLOCKCELL__?: {
      apiBase?: string;
      mcpKey?: string;
      wsUrl?: string;
      token?: string;
      error?: string;
      version?: string;
      platform?: string;
    };
  }
}
