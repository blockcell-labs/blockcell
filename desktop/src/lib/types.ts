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
  | 'chat'
  | 'tasks'
  | 'dashboard'
  | 'evolution'
  | 'skills'
  | 'memory'
  | 'files'
  | 'cron'
  | 'about'
  | 'settings';

export type ThemeMode = 'dark' | 'light';
export type Density = 'cozy' | 'compact';
export type ConnState = 'connecting' | 'ready' | 'demo' | 'error';

export interface ToolCall {
  id: string;
  name: string;
  /** 一行的参数摘要，如 query=TSLA 最新行情 */
  args: string;
  /** 人话摘要，折叠态只显示这一行 */
  summary: string;
  status: 'run' | 'ok' | 'fail' | 'rejected' | 'cancelled' | 'unknown';
  changes?: { action: string; path: string }[];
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
  /** 网关 `confirm_request` 带的受影响路径（真实事件里没有 command，只有 paths） */
  paths?: string[];
  scope: string[];
  hint: string;
  resolution?: ApprovalResolution;
}

export interface PlanStep {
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
  refs?: ContextRef[];
  id: string;
  role: 'user' | 'assistant';
  text: string;
  time: string;
  meta?: string;
  plan?: PlanStep[];
  tools?: ToolCall[];
  approval?: Approval;
  artifact?: ArtifactRef;
  /** 被用户停止 */
  stopped?: boolean;
  /** 仍在流式输出 */
  streaming?: boolean;
  /** 失败后的恢复提示 */
  failed?: boolean;
}

export interface SessionSummary {
  id: string;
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
export interface ContextRef {
  id: string;
  name: string;
  path?: string;
  localFile?: File;
  bytes?: number;
  kind: 'file' | 'skill' | 'agent' | 'folder';
  icon: string;
}

export type GatewayEvent = { agentId?: string } & (
  | { type: 'permission_state'; chatId: string; changeId: string; mode?: string; error?: string; approved: string[] }
  | { type: 'token'; chatId: string; delta: string }
  /** content 是网关给的整段最终文本（斜杠命令只有这个，没有 token 流） */
  | { type: 'message_done'; chatId: string; meta?: string; content?: string }
  | { type: 'error'; chatId: string; message: string }
  | {
      type: 'confirm_request';
      chatId: string;
      requestId: string;
      tool: string;
      why: string;
      command: string;
      paths: string[];
      scope: string[];
      hint: string;
    }
  | { type: 'session_bound'; clientChatId: string; chatId: string }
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

export interface ChatRequest {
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
      wsUrl?: string;
      token?: string;
      error?: string;
      version?: string;
      platform?: string;
    };
  }
}
