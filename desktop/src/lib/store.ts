import { useSyncExternalStore } from 'react';
import { appearance, initialTheme } from './appearance';
import type { ChartFocus } from './chat-ui';
import { builtins, parsePluginState, resolveView, type PluginState } from '../plugins/registry';
import { checkedNames, pluginBatch, sessionPlugin, targetsForTurn, type PluginDelivery, type PluginEntry, type PluginSpec } from '../plugins/project';
import { NAV } from './nav';
import { cancelPluginOpen, desktopPackages, placePlugin, supportsPackages, type DesktopAction, type InstalledPackage, type MarketEntry, type OnlineMarket, type PackageAction, type PreviewResult, type RetainedData } from '../plugins/packages';
import { enableSummary } from '../plugins/catalog-model';
import { PluginOpenQueue } from '../plugins/open-queue';
import { teamConfig, teamMentions, teamRequest, type TeamRequest } from './team';
import { proposalText } from '../features/project/assistant';
import { association, lastProjectChat } from '../features/project/sessions';
import { internalChannel, recentTasks } from './activity';
import { refreshProjects, resumeProject } from '../features/project/navigator';
import { Project, type ProjectInfo } from '../features/project/model';
import { MockGateway } from './mock-gateway';
import { mergeTool } from './tool-events';
import { approvalsOf, redact, withApprovals } from './approval';
import { checkHistory, compressReply, desktopSession, finishPreview, historyMessages, historySource, indexedHistory, readAgents, readOutline, sessionKey, taskBelongsTo } from './history';
import { settleDrafts, syncOutput, updateDrafts, type Artifact, type OutputState } from './artifacts';
import { isTauri, syncWindowTheme } from './tauri';
import { checkAttachments, uploadWorkspaceFile, validPath } from './attachments';
import { WsGateway, hasGatewayTarget, probeGateway, resolveGatewayTarget } from './ws-gateway';
import type { BootStage, GatewayHealth } from './ws-gateway';
import { observedTurn, type ConversationEvent, type RemoteTurn } from './web-run-state';
import { API, ApiError, apiReady, configureApi, desktopWeb, resetApi } from './api';
import type {
  ConfigDocument,
  CronReminder,
  CronPolicy,
  CronScheduleInput,
  EvolutionSummary,
  MemoryStats,
  SessionEntry,
  TaskInfo,
  ToolEvolutionRecord,
} from './api';
import {
  toCronRow,
  toFileRow,
  toMemoryGroups,
  toProposal,
  toSkillCard,
  toTaskCard,
} from './adapt';
import { dirOf, parseTime, relativeTime } from './format';
import { configString, maskProviderKeys } from './config';
import {
  CRON,
  FILES,
  MEMORY,
  PROPOSALS,
  SKILLS,
  TASKS,
} from './fixtures';
import type { CronRow, FileRow, MemoryGroup, Proposal, SkillCard, TaskCard } from './fixtures';
import type {
  ApprovalResolution,
  ChatMessage,
  ConnState,
  ContextRef,
  ModelSelection,
  Density,
  Gateway,
  GatewayEvent,
  SessionSummary,
  ToolCall,
  ThemeMode,
  ViewId,
} from './types';

let seq = 0;
const uid = (prefix: string) => `${prefix}-${++seq}`;
/**
 * 本地会话 id 会被当成 chat_id 发给网关并**永久留在服务端**。
 * 只用自增序号的话，每次启动都从 s-13 开始，撞上上一次留下的会话就会渲染出重复 key
 * （左侧列表同一行画两遍、点哪行都错）。加随机后缀保证跨启动唯一。
 */
const newChatId = () => `s-${++seq}-${Math.random().toString(36).slice(2, 7)}`;
const clock = () => new Date().toTimeString().slice(0, 5);

export interface ToastState {
  id: number;
  msg: string;
  action?: { label: string; run: () => void };
}

/** 每个数据源的加载状态。视图靠它决定显示骨架屏、错误条还是内容。 */
export interface LoadState {
  loading: boolean;
  error: string | null;
  at: number | null;
}

export type LoadKey =
  | 'sessions'
  | 'tasks'
  | 'skills'
  | 'memory'
  | 'files'
  | 'cron'
  | 'evolution'
  | 'config';

const idleLoad = (): LoadState => ({ loading: false, error: null, at: null });
const allIdle = (): Record<LoadKey, LoadState> => ({
  sessions: idleLoad(),
  tasks: idleLoad(),
  skills: idleLoad(),
  memory: idleLoad(),
  files: idleLoad(),
  cron: idleLoad(),
  evolution: idleLoad(),
  config: idleLoad(),
});

/** 危险动作前的确认框。由 `<ConfirmHost/>` 渲染，`resolve` 把结果交回调用方。 */
type DialogChoice = 'confirm' | 'alternative' | 'cancel' | 'installAndEnable';

export interface ConfirmState {
  id?: string;
  title: string;
  body: string;
  plugin?: (ReturnType<typeof enableSummary> & { author?: string; activation?: boolean | null; requested?: string[]; temporary?: boolean }) | null;
  alternative?: string | null;
  alternativeDanger?: boolean;
  confirmLabel: string;
  danger: boolean;
  resolve: (choice: DialogChoice) => void;
}

export interface AppState {
  remoteTurn?: RemoteTurn;
  view: ViewId;
  plugins: PluginState;
  localPackages: InstalledPackage[];
  retainedData: RetainedData[];
  legacyBytes: number;
  pluginMarket: MarketEntry[];
  onlineMarket: OnlineMarket | null;
  marketActivity: string;
  packageBusy: boolean;
  openingPackage: string | null;
  pluginWorkspace: { ticket: string; item: InstalledPackage; ready: boolean; pendingCommand?: string } | null;
  packageError: string;
  backViews: ViewId[];
  forwardViews: ViewId[];
  theme: ThemeMode;
  density: Density;
  chatSize: 'standard' | 'large';
  enterSends: boolean;
  chatSteps: 'compact' | 'standard' | 'detailed';
  inspector: boolean;
  inspTab: 'run' | 'ctx' | 'out' | 'project';
  palette: boolean;
  tray: boolean;
  conn: ConnState;
  gatewayKind: 'ws' | 'mock';
  bootStage: BootStage | null;
  reconnecting: boolean;
  bootError: string;
  connectionError: string;
  threadError: string;
  /** 真实网关的 /v1/health 内容（演示模式为 null） */
  health: GatewayHealth | null;
  apiBase: string;
  agentId: string;
  sessions: SessionSummary[];
  activeId: string;
  messages: Record<string, ChatMessage[]>;
  running: boolean;
  queued: number;
  approvals: number;
  /** 是否连着真实网关（false = 演示数据） */
  live: boolean;
  loads: Record<LoadKey, LoadState>;
  /** 动作级 pending，key 形如 `task:cancel:<id>`，按钮据此禁用并转圈 */
  pending: Record<string, boolean>;
  /** 每个页面左侧列表选中的行，视图用它做筛选 */
  filters: Record<string, string>;
  pageQuery: string;
  newSessionSeq: number;
  /**
   * 左列表点击计数。同一个 id 连点两次时 filters 不变、effect 不会重跑，
   * 设置页那种「点一行滚到对应分组」就会失效，所以这里另给一个会变的信号。
   */
  filterSeq: number;

  tasks: TaskCard[];
  skills: SkillCard[];
  memory: MemoryGroup[];
  memoryStats: MemoryStats | null;
  /** 记忆检索关键词，空串表示浏览全部 */
  memoryQuery: string;
  files: FileRow[];
  /** 文件页当前目录（工作区相对路径） */
  filePath: string;
  cron: CronRow[];
  cronInbox: CronReminder[];
  cronInboxRevision?: string;
  cronInboxError?: string;
  proposals: Proposal[];
  /** 工具进化记录（改的是工具实现，和技能进化分两套） */
  toolEvolutions: ToolEvolutionRecord[];
  evolutionSummary: EvolutionSummary | null;
  config: ConfigDocument | null;
  configDraft: ConfigDocument | null;
  savedRevision?: string;
  modelSetupOpen?: boolean;
  modelSetupRevision?: string;
  /** 当前打开的文本文件预览 */
  filePreview: { path: string; name: string } | null;
  fileEdit: { path: string; origin: 'settings' | 'memory' | 'files'; scroll: number } | null;
  memoryInferred: boolean;
  confirm: ConfirmState | null;
  /** 本轮生成开始的时间戳，用来算「已运行 N 秒」 */
  runSince: number | null;
  toast: ToastState | null;
}

/* ---------------- 种子数据（演示模式） ---------------- */

function seedSessions(): SessionSummary[] {
  return [
    {
      id: 's1',
      title: '合并三份订单 CSV 并发送摘要',
      preview: '等你确认 send_mail',
      time: '刚刚',
      state: 'wait',
    },
    { id: 's2', title: '监控特斯拉股价并提醒', preview: '已挂上定时任务', time: '09:31', state: 'run' },
    { id: 's3', title: '竞品定价对比报告', preview: '产出 1 份 xlsx', time: '昨天', state: 'done' },
    { id: 's4', title: '审查 flaky 测试并出补丁', preview: '最小补丁已生成', time: '昨天', state: 'done' },
    { id: 's5', title: '整理 Q4 财务报表', preview: '生成对比 PDF', time: '昨天', state: 'done' },
    { id: 's6', title: '每日盘前摘要（定时）', preview: '今天 08:45 成功', time: '08:45', state: 'done' },
    { id: 's7', title: '邮件发送失败排查', preview: 'SMTP 授权码失效', time: '周一', state: 'done' },
  ];
}

function simpleThread(prompt: string, reply: string): ChatMessage[] {
  return [
    { id: uid('m'), role: 'user', text: prompt, time: clock() },
    { id: uid('m'), role: 'assistant', text: reply, time: clock(), meta: '已完成' },
  ];
}

function seedMessages(): Record<string, ChatMessage[]> {
  return {
    s1: [
      {
        id: 'm-s1-1',
        role: 'user',
        text: '合并 ~/work/blockcell/orders 下三份 CSV，按 order_id 去重，出一份 Q4 汇总，然后发邮件给团队。',
        time: '09:24',
      },
      {
        id: 'm-s1-2',
        role: 'assistant',
        time: '09:24',
        meta: '已完成 2 个工具',
        text: '计划分三步：只读检查 → 去重合并 → 落盘并发送。落盘和发信都会单独向你确认。',
        plan: [
          { n: '1', title: '只读检查', desc: '读 3 个 CSV，统计行数与重复 order_id' },
          { n: '2', title: '落盘写入', desc: '写入前单独确认，可撤销' },
          { n: '3', title: '发送摘要', desc: '走本地 SMTP，不发正文到第三方' },
        ],
        tools: [
          {
            id: 't1',
            name: 'file_ops',
            args: 'read=orders_*.csv',
            summary: '3 个文件 · 12,480 行',
            status: 'ok',
            duration: '0.8s',
            body:
              '{\n  "op": "read",\n  "paths": ["orders_2026-09.csv", "orders_2026-10.csv", "orders_2026-11.csv"],\n  "rows": 12480,\n  "duplicated_order_id": 214\n}',
          },
          {
            id: 't2',
            name: 'shell_run',
            args: 'merge_orders.py --dedupe',
            summary: '去重 214 行 · 3.1 MB',
            status: 'ok',
            duration: '2.4s',
            body:
              '{\n  "cmd": "python3 scripts/merge_orders.py --dedupe --out outputs/订单合并-2026Q4.xlsx",\n  "exit_code": 0,\n  "rows_out": 12266\n}',
          },
        ],
        artifact: {
          name: '订单合并-2026Q4.xlsx',
          meta: '3.1 MB · outputs/ · 12,266 行',
          path: 'outputs/订单合并-2026Q4.xlsx',
        },
      },
      {
        id: 'm-s1-3',
        role: 'assistant',
        time: '09:26',
        meta: '失败 · 1 个工具未完成',
        failed: true,
        text: '汇总表已生成。发信这一步卡在凭据上：钥匙串里没有可用的 SMTP 授权码，先请你确认一次再重试。',
        approval: {
          requestId: 'req-seed',
          tool: 'send_mail',
          why: '需要读取本地钥匙串中的 SMTP 授权码，并向 smtp.example.com 发起外发连接。',
          command: 'send_mail --to team@example.com --subject "盘前摘要 2026-12-11"',
          scope: ['网络出站 smtp', '读取钥匙串', '发送到 team@example.com'],
          hint: '允许一次只对本次发送生效',
        },
        tools: [
          {
            id: 't3',
            name: 'send_mail',
            args: 'to=team@example.com',
            summary: '授权码错误 · 未发送',
            status: 'fail',
            duration: '0.6s',
            body:
              'SMTPAuthenticationError: 535 5.7.8 用户名或授权码错误\n  at channels/src/mail.rs:212\n\n提示：邮件技能尚未配置授权码（设置 → 通道与通知 → 邮件）。',
          },
        ],
      },
    ],
    s2: simpleThread(
      '监控特斯拉股价，跌破 200 提醒我，工作日盘中每 5 分钟看一次。',
      '监控已挂上：tsla-price-watch，工作日 09:00–16:00 每 5 分钟检查一次，跌破 200 推送系统通知。当前价 214.32，距阈值还有 7.2%。',
    ),
    s3: simpleThread(
      '把这三家竞品的定价页抓下来，做一份对比表。',
      '已抓取 3 个站点共 42 个 SKU，按价格带分组，产出 outputs/竞品定价对比.xlsx。注意其中一家把年付价写成了月付，已按注释修正。',
    ),
    s4: simpleThread(
      'test_scheduler 里的用例偶发失败，帮我定位并给最小补丁。',
      '根因是 tick 测试依赖真实时钟，在 CI 上跨秒边界时抖动。补丁改成注入 fake clock，diff 已放在 outputs/flaky-test-补丁.diff。',
    ),
    s5: simpleThread(
      '整理 Q4 财务报表，出一份对比 PDF。',
      '已合并 3 张表、校对 12 处口径差异，产出 xlsx 与 PDF 各一份，PDF 里的差异项标了出处页码。',
    ),
    s6: simpleThread(
      '每天 8:45 生成盘前摘要。',
      '今天 08:45 已生成并写入 outputs/每日盘前摘要-12-11.md，持仓 5 只、隔夜要闻 3 条。',
    ),
    s7: simpleThread(
      '为什么邮件发不出去？',
      'SMTP 返回 535，是授权码失效（不是网络问题）。重新生成授权码后填到设置 → 通道与通知 → 邮件即可。',
    ),
  };
}

/* ---------------- 工具 ---------------- */

function messageOf(error: unknown): string {
  if (error instanceof ApiError) {
    return error.status ? `${error.message}（${error.status}）` : error.message;
  }
  return error instanceof Error ? error.message : String(error);
}

function toSessionSummary(entry: SessionEntry): SessionSummary {
  return {
    id: sessionKey(entry.channel, entry.account_id, entry.chat_id),
    accountId: entry.account_id ?? undefined,
    serverId: entry.id,
    chatId: entry.chat_id,
    title: entry.name?.trim() || '未命名会话',
    preview: `${entry.message_count} 条消息`,
    time: relativeTime(entry.updated_at),
    updatedAt: parseTime(entry.updated_at)?.getTime(),
    state: 'done',
    agent: entry.agent_id || 'default',
    channel: entry.channel,
    count: entry.message_count,
    demo: false,
  };
}

/** 页面 → 进页时要保证已加载的数据源 */
const VIEW_LOAD: Record<ViewId, LoadKey[]> = {
  plugins: [],
  chat: ['sessions', 'tasks'],
  tasks: ['tasks'],
  evolution: ['evolution'],
  skills: ['skills'],
  memory: ['memory'],
  knowledge: [],
  files: ['files'],
  cron: ['cron'],
  about: [],
  settings: ['config'],
};

/** 进页时数据超过这个时间就顺手刷一下，避免看到几十分钟前的列表 */
const STALE_MS = 20_000;

/* ---------------- Store ---------------- */

/**
 * 深链：?view=tasks&theme=light&palette=1&tray=1&empty=1
 * 方便演示时直接跳页，也方便无头截图逐屏验收。
 */
function readDeepLink(): Partial<AppState> {
  const params = new URLSearchParams(location.search);
  const patch: Partial<AppState> = {};
  const view = params.get('view');
  const page = NAV.find(item => item.id === view);
  if (page) {
    patch.view = page.id;
    patch.inspector = view === 'chat';
  }
  const density = params.get('density');
  if (density === 'compact' || density === 'cozy') patch.density = density;
  if (params.get('palette') === '1') patch.palette = true;
  if (params.get('tray') === '1') patch.tray = true;
  if (params.get('empty') === '1') {
    patch.activeId = 'new';
    patch.view = 'chat';
    patch.inspector = false;
  }
  return patch;
}

type AgentChat = Pick<AppState, 'sessions' | 'messages' | 'activeId' | 'approvals'>;
type Turn = { content: string; refs: ContextRef[]; planOnly: boolean; chartFocus?: ChartFocus; team?: TeamRequest; modelSelection?: ModelSelection; disabledMcpServers?: string[]; project?: OutputState['project']; delivery?: PluginDelivery; onReply?: (reply: ChatMessage) => void };
function canEditQueued(turn: Turn) {
  return !turn.onReply && !turn.delivery && !turn.content.startsWith('/');
}

type Run = {
  agentId: string; id: string; chatId: string; started: number; queue: {id:string; turn:Turn}[];
  pluginDrafts?: string[];
  delta?: string; frame?: number;
  onReply?: Turn['onReply'];
  project?: OutputState['project'];
};
const runKey = (agentId: string, id: string) => JSON.stringify([agentId, id]);
const scopedLoads: LoadKey[] = ['sessions', 'tasks', 'memory', 'files', 'cron'];

class Store {
  private readonly chartFocus = new WeakMap<ChatMessage, ChartFocus>();

  focusChart(messageId:string, focus?:ChartFocus) {
    const latest = this.state.messages[this.state.activeId]?.at(-1);
    if (!latest || latest.id !== messageId || latest.role !== 'assistant' || latest.streaming) return;
    if (focus) this.chartFocus.set(latest,focus);
    else this.chartFocus.delete(latest);
  }

  readonly drafts = new Map<string, { value: string; chips: ContextRef[]; planOnly: boolean; quotes?: string[]; cardPlugin?: import('./chat-ui').CardPlugin }>();
  private readonly chatModels = new Map<string, ModelSelection | null>();
  private readonly teams = new Map<string, string>();
  private readonly mcpExclusions = new Map<string, string[]>();
  mcpTarget?: string;
  private readonly preferredModels = new Map<string, ModelSelection | null>();
  private state: AppState;
  private readonly listeners = new Set<() => void>();
  private gateway: Gateway;
  private offEvent: (() => void) | null = null;
  private offState: (() => void) | null = null;
  private readonly grants = new Set<string>();
  private readonly draftChats = new Map<string, string>();
  private permissionChange?: { agent: string; chat: string; change: string; full: boolean; timer: number };
  private permissionEpoch = 0;
  private readonly chats = new Map<string, AgentChat>();
  private readonly runs = new Map<string, Run>();
  private readonly requests = new Map<LoadKey, symbol>();
  private readonly taskUpdates = new Map<string, Partial<TaskCard>>();
  private scope = 0;
  private inboxRequest = 0;
  private restoring = true;
  private resumeTarget?: { agent: string; session: string | null; chat?: string; project?: string | null };
  private readonly historyCache = new WeakSet<ChatMessage[]>();
  private threadRequest?: AbortController;
  private toolsRequest?: AbortController;
  private toastTimer: number | null = null;
  private memoryTimer: number | null = null;

  private connection = new AbortController();
  private starting: Promise<void> | null = null;
  private disposed = false;
  private sessionTimer: number | null = null;
  private readonly narrow = window.matchMedia?.('(max-width: 1240px)');
  private wideInspector = appearance('inspector');
  private readonly outputs = new Map<string, OutputState>();

  get output(): OutputState { return this.sessionOutput(this.state.activeId); }

  private sessionOutput(id: string): OutputState {
    const key = runKey(this.state.agentId, id);
    let output = this.outputs.get(key);
    if (!output) {
      output = { tabs: [], known: new Map() };
      this.outputs.set(key, output);
    }
    return output;
  }

  sharedProject(output: OutputState): boolean {
    return !!output.project && [...this.outputs.values()].some(other => other !== output && other.project === output.project);
  }

  private activateProject(output: OutputState): void {
    const project = output.project;
    if (!project) return;
    project.useChat(output);
    const { activeId, agentId, sessions } = this.state;
    if (!project.info.recentId || activeId === 'new') return;
    const session = sessions.find(item => item.id === activeId);
    if (!session || session.demo || !desktopSession(session)) return;
    const chat = session.chatId ?? activeId;
    association(chat, agentId, project.info.recentId);
    lastProjectChat(agentId, project.info.recentId, chat);
  }

  attachProject(project: Project, tab: 'project' | 'out'): void {
    const output = this.output;
    if (output.project !== project) this.releaseProject(output);
    output.project = project;
    this.activateProject(output);
    this.setInspTab(tab);
  }

  detachProject(project: Project): void {
    const { activeId, agentId, sessions, inspTab, inspector } = this.state;
    if (this.output.project !== project) return;
    const session = sessions.find(item => item.id === activeId);
    if (session && desktopSession(session)) association(session.chatId ?? activeId, agentId, null);
    this.releaseProject(this.output);
    if (inspTab === 'project') this.setInspTab('run');
    else this.setInspector(inspector);
  }

  releaseProject(output: OutputState): void {
    if (!output.project) return;
    if (!this.sharedProject(output)) output.project.close();
    delete output.project;
    if (output.manual === 'project') output.manual = 'run';
    if (output === this.output && this.state.live && !this.restoring) this.rememberSession();
  }

  private belongsToProject(session: SessionSummary, project: NonNullable<OutputState['project']>) {
    if (project.info.recentId) return this.projectId(session) === project.info.recentId;
    const agent = this.state.agentId;
    if (session.demo || !desktopSession(session) || (session.agent && session.agent !== agent)) return false;
    const active = this.outputs.get(runKey(agent, session.id))?.project;
    return active === project;
  }

  private boundProjects = new Map<string,string|null>();

  historyProjectRoot(sessionId: string) {
    if (sessionId !== this.state.activeId) return;
    const project = this.output.project;
    const session = this.state.sessions.find(item => item.id === sessionId);
    if (project?.info.recentId && session && this.belongsToProject(session, project)) return project.root;
  }

  projectId(session: SessionSummary) {
    const agent = this.state.agentId;
    if (session.demo || !desktopSession(session) || (session.agent && session.agent !== agent)) return;
    const active = this.outputs.get(runKey(agent, session.id))?.project;
    const key = runKey(agent,session.chatId ?? session.id);
    if (this.boundProjects.has(key)) return this.boundProjects.get(key);
    return active ? active.info.recentId ?? null : association(session.chatId ?? session.id, agent) ?? undefined;
  }

  pluginSession({ manifest, origin }: InstalledPackage) {
    if (!origin || origin.agent !== this.state.agentId) return;
    const draft = sessionPlugin(origin.agent, origin.chat, origin.recent);
    if (!draft) return;
    try {
      if (manifest.id !== `local.generated.${draft}` && !pluginBatch(draft).some(entry => manifest.id === `local.generated.${entry.draft}`)) return;
    } catch { return; }
    return this.state.sessions.find(item => (item.chatId ?? item.id) === origin.chat && this.projectId(item) === origin.recent)?.id;
  }

  startPluginEdit(item: InstalledPackage) {
    const key = runKey(this.state.agentId, 'new');
    if (this.drafts.has(key) || this.outputs.get(key)?.project) return this.toast('请先处理新对话中已有的草稿或项目');
    this.drafts.set(key, { value: `请帮我修改「${item.manifest.name}」插件：`, chips: [], planOnly: false });
    if (!this.showBlank()) this.drafts.delete(key);
  }

  get projectBinding() {
    const { sessions, activeId, agentId } = this.state;
    const session = sessions.find(item => item.id === activeId);
    const project = this.output.project;
    const recent = project ? project.info.recentId ?? null : session && this.projectId(session);
    if (recent === undefined) return;
    return recent && sessionPlugin(agentId, this.permissionChat ?? '', recent) ? 'plugin' : 'project';
  }

  async preparePlugin(target: InstalledPackage | PluginSpec[], messageId: string): Promise<PluginDelivery | undefined> {
    const item = Array.isArray(target) ? undefined : target;
    const names = Array.isArray(target) ? checkedNames(target.map(entry => entry.name)) : [target.manifest.name];
    const plugins = Array.isArray(target) ? target.map((entry, index) => ({ ...entry, name: names[index] })) : undefined;
    const { agentId, activeId } = this.state;
    const origin = this.output;
    const model = this.chatModel;
    const gateway = this.gateway;
    const chat = this.permissionChat;
    if (!chat || activeId === 'new') throw Error('请回到提出插件计划的桌面会话');
    const current = () => this.output === origin && this.state.view === 'chat' &&
      this.state.agentId === agentId && this.state.activeId === activeId &&
      this.permissionChat === chat && this.state.messages[activeId]?.at(-1)?.id === messageId;
    const check = () => {
      if (!current() || this.state.running || this.state.remoteTurn || this.historyOnly ||
          this.gateway !== gateway || model?.provider !== this.chatModel?.provider || model?.model !== this.chatModel?.model ||
          this.projectBinding !== undefined || association(chat, agentId) || !this.state.live || this.state.plugins.safeMode ||
          (item && !this.state.localPackages.some(pkg => pkg.source === item.source && pkg.manifest.id === item.manifest.id && pkg.revision === item.revision && pkg.digest === item.digest))) {
        throw Error('项目、会话或插件状态已变化，请保存文件并确认后重试');
      }
    };
    check();
    const source = item?.manifest.id;
    const link = item?.source === 'project' ? item.origin : undefined;
    if (item?.source === 'project' && (!link || link.agent !== agentId)) throw Error('请切换到创建此插件的智能体后再修改');
    const forkKey = `plugin-fork:${JSON.stringify([agentId, source])}`;
    const saved = source && !link ? window.localStorage.getItem(forkKey) : null;
    const destination = link?.recent ?? saved;
    const consent = 'AI 可读写项目文件、按会话权限运行命令，文件内容可能发送给模型服务商。命令的访问范围不限于该目录。';
    if (destination && item) {
      const draft = sessionPlugin(agentId, chat, destination) ?? (link ? item.manifest.id.slice('local.generated.'.length) : undefined);
      if (!draft || (link ? source !== `local.generated.${draft}` && !pluginBatch(draft).some(entry => source === `local.generated.${entry.draft}`) : window.localStorage.getItem(`plugin-sample:${draft}`) !== source)) throw Error('找不到对应源码，请从最近项目中打开原会话');
      if (!await this.confirmDialog({ title: '需要修改插件项目', confirmLabel: '确认修改', danger: false,
        body: `将当前对话绑定到「${item.manifest.name}」${link ? '的原项目' : '已有的独立副本'}，保留现有修改。完成后可预览和更新插件。\n\n${consent}` })) return;
      check();
      if (!await resumeProject(destination, current, true)) return;
      const bound = origin.project;
      if (!current() || !bound?.info.trusted || bound.info.recentId !== destination || bound.running || bound.busy || bound.dirty || this.state.plugins.safeMode) throw Error('请检查原项目授权、运行状态和未保存的文件');
      if (sessionPlugin(agentId, chat, destination, draft) !== draft) throw Error('此会话已有其他插件草稿');
      return { draft };
    }
    const multiple = names.length > 1;
    if (item) {
      if (!await this.confirmDialog({ title: '需要修改插件项目', confirmLabel: '确认修改', danger: false,
        body: `将为「${item.manifest.name}」自动创建并信任独立项目，当前对话将切换为项目对话。原插件保持不变，不复制数据或授权，副本需单独安装。\n\n${consent}` })) return;
    } else {
      if (!await this.confirmDialog({ id: uid('plugin-trust'), title: multiple ? `创建 ${names.length} 个插件` : '创建插件项目', confirmLabel: '信任并创建', danger: false,
        body: `将为「${names.join('」「')}」创建并信任一个项目，当前对话将切换为项目对话。${multiple ? '每个插件使用独立目录。' : ''}创建项目不会授予插件运行权限，安装时另行确认。\n\n${consent}` })) return;
    }
    check();
    const name = multiple ? `${names[0]}等 ${names.length} 个插件` : names[0];
    const { invoke } = await import('@tauri-apps/api/core');
    check();
    const info = await invoke<ProjectInfo & { draft: string; batch?: PluginEntry[] }>('prepare_plugin_project', { source, revision: item?.revision, name, names: multiple ? names : undefined });
    const copy = new Project(info);
    try {
      copy.root = (await copy.call<string>('location')).replaceAll('\\', '/').replace(/\/+$/, '');
      check();
      if (multiple) {
        if (info.batch?.length !== names.length || info.batch.some((entry, index) => entry.name !== names[index]) || info.batch[0].draft !== info.draft) throw Error('桌面端未建立完整的插件目录，请重新启动更新后的 Desktop');
        window.localStorage.setItem(`plugin-batch:${info.draft}`, JSON.stringify(info.batch));
        pluginBatch(info.draft);
      }
      if (!copy.root || !info.trusted || !info.recentId || association(chat, agentId) ||
          sessionPlugin(agentId, chat, info.recentId, info.draft) !== info.draft) throw Error('未能关联插件项目，请在最近项目中检查副本');
      if (source) {
        window.localStorage.setItem(`plugin-sample:${info.draft}`, source);
        window.localStorage.setItem(forkKey, info.recentId);
      }
      this.attachProject(copy, 'project');
      void copy.refresh();
      void copy.review.load();
      return { draft: info.draft, creation: plugins ? { plugins, batch: info.batch ?? [] } : undefined };
    } finally {
      if (origin.project !== copy) copy.close();
      void refreshProjects();
    }
  }

  openWorkspace(recentId: string, target?: string) {
    const { agentId, sessions } = this.state;
    const last = !target && lastProjectChat(agentId, recentId);
    const preferred = target ?? sessions.find(item => (item.chatId ?? item.id) === last)?.id;
    const existing = preferred && this.outputs.get(runKey(agentId, preferred))?.project;
    if (existing && existing.info.recentId === recentId) return existing;
    if (this.output.project?.info.recentId === recentId) return this.output.project;
    for (const [key, output] of this.outputs) {
      if (output.project?.info.recentId === recentId && JSON.parse(key)[0] === agentId) return output.project;
    }
  }

  enterProject(project: Project, target?: string): boolean {
    const { agentId } = this.state;
    const recentId = project.info.recentId;
    const last = recentId && lastProjectChat(agentId, recentId);
    const matches = this.projectSessions(project);
    const session = target ? matches.find(item => item.id === target) :
      matches.find(item => (item.chatId ?? item.id) === last) ?? matches[0];
    if (target && target !== 'new' && !session) {
      this.toast('项目会话已变化，请重新选择');
      return false;
    }
    if (!session) return this.showBlank(project);
    const output = this.sessionOutput(session.id);
    if (output.project && output.project !== project) {
      if (!target) return this.showBlank(project);
      this.toast('此会话已有独立的项目工作区，请重新选择');
      return false;
    }
    output.project = project;
    output.manual = 'project';
    this.selectSession(session.id);
    this.setInspTab('project');
    return true;
  }

  projectSessions(project = this.output.project): SessionSummary[] {
    if (!project) return [];
    return this.state.sessions.filter(session => this.belongsToProject(session, project))
      .sort((left, right) => (right.updatedAt ?? Number.MAX_SAFE_INTEGER) - (left.updatedAt ?? Number.MAX_SAFE_INTEGER));
  }

  syncArtifacts(files: Artifact[], entering: boolean): void {
    const output = this.output;
    if (!entering && files.length === output.known.size && files.every(file => output.known.get(file.path) === file.revision)) return;
    const last = this.state.messages[this.state.activeId]?.at(-1);
    syncOutput(output, files, last?.streaming ? last.id : undefined);
    if (output.manual === 'closed') this.set({ inspector: false });
    else if (output.manual) this.set({ inspector: true, inspTab: output.manual });
    else if (files.length && this.state.live) this.set({ inspector: true, inspTab: 'out' });
    else if (entering) this.set({ inspTab: 'run' });
    else this.set({});
  }

  browseArtifacts(mode: 'landing' | 'list' = 'list'): void {
    const output = this.output;
    output.active = output.automatic = undefined;
    output.browsing = mode;
    output.pinnedSelection = false;
    this.setInspTab('out');
  }

  openArtifact(path: string, follow = false): void {
    const output = this.output;
    if (!output.known.has(path)) return this.toast('文件已删除或不在当前会话中');
    if (!output.tabs.includes(path)) output.tabs.push(path);
    output.browsing = undefined;
    output.active = path;
    output.automatic = follow ? path : undefined;
    output.pinnedSelection = !follow;
    if (follow) output.reading = undefined;
    output.updated?.delete(path);
    this.setInspTab('out');
  }

  closeArtifact(path: string, mode: 'one' | 'others' | 'right' | 'all' = 'one'): void {
    const output = this.output;
    const index = output.tabs.indexOf(path);
    if (index < 0) return;
    if (mode === 'one') output.tabs.splice(index, 1);
    else if (mode === 'right') output.tabs.splice(index + 1);
    else output.tabs = mode === 'others' ? [path] : [];
    if (!output.tabs.length || output.browsing) return this.browseArtifacts();
    if (!output.active || !output.tabs.includes(output.active)) output.active = output.tabs[index] ?? output.tabs.at(-1);
    output.automatic = undefined;
    output.pinnedSelection = !!output.active;
    if (output.active) output.updated?.delete(output.active);
    this.setInspTab('out');
  }

  private showInspector(activeId: string): boolean {
    return !this.narrowWindow && this.wideInspector === 'open' && activeId !== 'new';
  }

  private readonly onResize = () => {
    if (this.state.view === 'chat' && this.output.project) return;
    this.set({ inspector: this.state.view === 'chat' && this.showInspector(this.state.activeId) });
  };

  get narrowWindow(): boolean {
    return this.narrow?.matches ?? false;
  }

  constructor() {
    const mock = new MockGateway();
    const chatSteps = appearance('chatSteps');
    this.gateway = mock;
    this.state = {
      view: 'chat',
      plugins: parsePluginState(appearance('plugins')),
      pluginWorkspace: null,
      localPackages: [], retainedData: [], legacyBytes: 0, pluginMarket: [], onlineMarket: null, marketActivity: '', packageBusy: false, openingPackage: null, packageError: '',
      backViews: [],
      forwardViews: [],
      theme: initialTheme(),
      density: appearance('density') === 'compact' ? 'compact' : 'cozy',
      chatSize: appearance('chatSize') === 'large' ? 'large' : 'standard',
      enterSends: appearance('enterSends') === 'true',
      chatSteps: chatSteps === 'compact' || chatSteps === 'detailed' ? chatSteps : 'standard',
      inspector: true,
      inspTab: 'run',
      palette: false,
      tray: false,
      conn: mock.state,
      gatewayKind: mock.kind,
      bootStage: null,
      reconnecting: false,
      bootError: '',
      connectionError: '',
      threadError: '',
      health: null,
      apiBase: 'http://127.0.0.1:8787',
      agentId: 'default',
      sessions: seedSessions(),
      activeId: 's1',
      messages: seedMessages(),
      running: false,
      queued: 0,
      approvals: 1,
      live: false,
      loads: allIdle(),
      pending: {},
      filters: {},
      pageQuery: '',
      newSessionSeq: 0,
      filterSeq: 0,
      tasks: TASKS,
      skills: SKILLS,
      memory: MEMORY,
      memoryStats: null,
      memoryQuery: '',
      files: FILES,
      filePath: '.',
      cron: CRON,
      cronInbox: [],
      proposals: PROPOSALS,
      toolEvolutions: [],
      evolutionSummary: null,
      config: null,
      configDraft: null,
      filePreview: null,
      fileEdit: null, memoryInferred: false,
      confirm: null,
      runSince: null,
      toast: null,
      ...readDeepLink(),
    };
    this.state.view = resolveView(this.state.view, this.state.plugins);
    this.onResize();
    this.narrow?.addEventListener?.('change', this.onResize);

    if (hasGatewayTarget()) {
      this.clearDemoData();
      this.set({ gatewayKind: 'ws', conn: 'connecting', apiBase: '', bootStage: 'init' });
      return;
    }
    this.wire(mock);
    mock.connect();
  }

  private wire(gw: Gateway): void {
    if (gw instanceof WsGateway) gw.conversation = frame => {
      if (this.gateway === gw && !this.disposed) this.observeConversation(frame);
    };
    let revision = 0;
    this.offEvent?.();
    this.offState?.();
    this.offState = gw.onState((conn) => {
      const current = ++revision;
      if (conn !== 'ready') {
        this.cancelSessionRefresh();
        this.resetPermissions();
      }
      const reconnecting = gw instanceof WsGateway && gw.retrying;
      const connectionError = gw instanceof WsGateway ? gw.lastError : '';
      this.set({ conn, connectionError, reconnecting, remoteTurn:undefined,
        bootError: this.state.bootStage && conn === 'error' && !reconnecting ? connectionError : '' });
      if (conn === 'ready') {
        if (this.state.bootStage) this.set({ bootStage: 'prepare' });
        else this.toast('已重新连接到网关');
        const recover = current > 1 && this.state.health?.conversation_watch === 1;
        const initial = Promise.all([recover ? this.reconcileConversation() : this.load('sessions'), this.load('config')]);
        void this.ensureLoaded(this.state.view);
        void initial.then(() => {
          if (!this.disposed && this.gateway === gw && current === revision && this.state.bootStage) {
            this.set({ bootStage: null });
          }
        });
      }
      if (conn === 'error') {
        for (const run of this.runs.values()) this.failRun(run, '连接已断开，请重连后重试');
      }
    });
    this.offEvent = gw.onEvent((event) => this.handleEvent(event));
  }

  bootstrap(): Promise<void> {
    return this.state.gatewayKind === 'ws' ? this.retryGateway() : Promise.resolve();
  }

  retryGateway(): Promise<void> {
    if (this.starting) return this.starting;
    if (this.disposed || this.state.conn === 'ready' || this.state.gatewayKind !== 'ws') return Promise.resolve();
    this.starting = this.startGateway().finally(() => { this.starting = null; });
    return this.starting;
  }

  async restartGateway(firstSetup = false): Promise<boolean> {
    const key = 'gateway:restart';
    if (!isTauri() || this.state.pending[key]) return false;
    this.setPending(key, true);
    try {
      if (firstSetup && this.state.conn === 'ready') await this.load('tasks');
      const { agentId, health, config, modelSetupRevision, loads, running, remoteTurn, sessions, queued } = this.state;
      const activity = this.desktopActivity;
      const idleSetup = firstSetup && agentId === 'default' && health?.needs_model_setup === true &&
        !!modelSetupRevision && modelSetupRevision === config?._revision && activity.connected &&
        !loads.tasks.loading && !loads.tasks.error && !!loads.tasks.at && !activity.tasks && !activity.approvals &&
        !activity.generating && !running && !remoteTurn && !queued && !sessions.some(item => item.state === 'run' || item.state === 'wait');
      if (!idleSetup && !await this.confirmDialog({ title: '重启本地网关？', body: '会中断进行中的对话、任务和服务。请确认已完成重要操作。', confirmLabel: '重启网关', danger: true })) return false;
      const { invoke } = await import('@tauri-apps/api/core');
      await invoke('restart_gateway');
      return true;
    } catch (reason) {
      this.toast(messageOf(reason));
      return false;
    } finally {
      this.setPending(key, false);
    }
  }

  private async startGateway(): Promise<void> {
    this.connection.abort();
    this.connection = new AbortController();
    const { signal } = this.connection;
    this.resetPermissions();
    this.gateway.disconnect();
    this.set({ conn: 'connecting', bootError: '', connectionError: '', reconnecting: false,
      bootStage: this.state.bootStage ? 'check' : null });
    const refresh = async () => {
      if (this.state.bootStage) this.set({ bootStage: 'check' });
      const target = await resolveGatewayTarget(stage => {
        if (!signal.aborted && (this.state.bootStage === 'check' || this.state.bootStage === 'spawn')) {
          this.set({ bootStage: stage });
        }
      });
      if (signal.aborted) throw new Error('连接已取消');
      if (this.state.bootStage) this.set({ bootStage: 'health' });
      const probe = await probeGateway(target.url, signal);
      if (signal.aborted) throw new Error('连接已取消');
      if (!probe.ok) throw new Error('网关健康检查未通过，请确认服务已就绪。');
      const origin = new URL(target.url).origin.replace(/^ws/, 'http');
      configureApi(origin, target.token, target.mcpKey);
      this.set({ health: probe.health, apiBase: origin, live: true, bootStage: this.state.bootStage ? 'socket' : null });
      if (this.restoring) this.readResumeTarget();
      return target;
    };
    try {
      const target = await refresh();
      if (signal.aborted) return;
      const ws = new WsGateway(target, refresh);
      this.gateway = ws;
      this.wire(ws);
      ws.connect();
    } catch (error) {
      if (signal.aborted) return;
      const message = error instanceof Error ? error.message : String(error);
      this.set({ conn: 'error', connectionError: message, bootError: this.state.bootStage ? message : '' });
    }
  }

  dispose(): void {
    if (this.disposed) return;
    if (this.state.pluginWorkspace) this.closePlugin(this.state.pluginWorkspace.ticket);
    this.disposed = true;
    this.threadRequest?.abort();
    this.toolsRequest?.abort();
    this.listeners.clear();
    this.narrow?.removeEventListener?.('change', this.onResize);
    this.connection.abort();
    this.offState?.();
    this.offEvent?.();
    this.resetPermissions();
    this.gateway.disconnect();
    this.scope++;
    for (const run of this.runs.values()) {
      if (run.frame !== undefined) window.cancelAnimationFrame(run.frame);
    }
    this.runs.clear();
    this.requests.clear();
    resetApi();
    this.cancelSessionRefresh();
    this.drafts.clear();
    this.chatModels.clear();
    this.teams.clear();
    this.mcpExclusions.clear();
    this.mcpTarget = undefined;
    this.preferredModels.clear();
    for (const project of new Set([...this.outputs.values()].map(output => output.project))) project?.close();
    this.outputs.clear();
    this.chats.clear();
    this.taskUpdates.clear();
    if (this.toastTimer !== null) window.clearTimeout(this.toastTimer);
    if (this.memoryTimer !== null) window.clearTimeout(this.memoryTimer);
  }

  private clearDemoData(): void {
    this.runs.clear();
    this.chats.clear();
    this.set({
      sessions: [],
      activeId: 'new',
      inspector: this.state.view === 'chat' && this.showInspector('new'),
      messages: {},
      running: false,
      queued: 0,
      approvals: 0,
      tasks: [],
      skills: [],
      memory: [],
      memoryStats: null,
      memoryQuery: '',
      files: [],
      filePath: '.',
      cron: [],
      cronInbox: [], cronInboxRevision: undefined, cronInboxError: undefined,
      proposals: [],
      toolEvolutions: [],
      evolutionSummary: null,
      config: null,
      configDraft: null,
      pageQuery: '',
      filePreview: null,
      fileEdit: null, memoryInferred: false,
      loads: allIdle(),
      pending: {},
      filters: {},
      filterSeq: 0,
      runSince: null,
    });
  }

  /* ------- 订阅 ------- */

  subscribe = (cb: () => void): (() => void) => {
    this.listeners.add(cb);
    return () => this.listeners.delete(cb);
  };

  getSnapshot = (): AppState => this.state;

  /**
   * 状态栏 / 标题栏 / 输入框共用的一套标签。
   * 连上真实网关后必须显示真实值或 `—`，绝不能再摆演示用的模型名 ——
   * 那会让人以为自己的任务跑在 claude-sonnet-4.5 上。
   */
  get modelLabel(): string {
    if (this.state.view === 'chat' && this.chatModel) return this.chatModel.model;
    if (this.state.agentId === 'default' && this.state.health?.needs_model_setup) return '待配置模型';
    if (this.state.conn === 'ready') return this.state.health?.model ?? '—';
    return this.state.conn === 'demo' ? 'claude-sonnet-4.5' : '—';
  }

  openMcp(name = ''): void {
    this.mcpTarget = name;
    this.setView('skills');
  }

  get disabledMcpServers(): string[] {
    return this.mcpExclusions.get(runKey(this.state.agentId, this.state.activeId)) ?? [];
  }

  toggleMcp(name: string): void {
    const current = this.disabledMcpServers;
    this.mcpExclusions.set(runKey(this.state.agentId, this.state.activeId),
      current.includes(name) ? current.filter(item => item !== name) : [...current, name]);
    this.set({});
  }

  get teamChoice(): string {
    return this.teams.get(runKey(this.state.agentId, this.state.activeId)) ??
      (this.state.activeId === 'new' ? teamConfig(this.state.config).defaultMode : 'auto');
  }

  setTeamChoice(choice: string): void {
    this.teams.set(runKey(this.state.agentId, this.state.activeId), choice);
    this.set({});
  }

  get chatModel(): ModelSelection | undefined {
    const { agentId, activeId } = this.state;
    const selected = this.chatModels.get(runKey(agentId, activeId));
    if (activeId !== 'new' || selected !== undefined) return selected ?? undefined;
    return this.preferredModel ?? undefined;
  }

  private get modelKey(): string {
    return `blockcell.desktop.model.${runKey(isTauri() ? 'native' : this.state.apiBase, this.state.agentId)}`;
  }

  private get preferredModel(): ModelSelection | null {
    const key = this.modelKey;
    if (!this.preferredModels.has(key)) {
      let route: ModelSelection | null = null;
      try {
        const saved = JSON.parse(window.localStorage.getItem(key) ?? 'null');
        if (typeof saved?.provider === 'string' && saved.provider && typeof saved.model === 'string' && saved.model) {
          route = { provider: saved.provider, model: saved.model };
        }
      } catch {}
      this.preferredModels.set(key, route);
    }
    return this.preferredModels.get(key) ?? null;
  }

  setChatModel(route: ModelSelection | null, remember = true): void {
    const key = runKey(this.state.agentId, this.state.activeId);
    const previous = this.chatModel;
    this.chatModels.set(key, route);
    if (remember || (previous && previous.provider === this.preferredModel?.provider && previous.model === this.preferredModel.model)) {
      this.preferredModels.set(this.modelKey, route);
      try {
        if (route) window.localStorage.setItem(this.modelKey, JSON.stringify(route));
        else window.localStorage.removeItem(this.modelKey);
      } catch {}
    }
    this.set({});
  }

  private resetPermissions(): void {
    this.permissionEpoch++;
    if (this.permissionChange) window.clearTimeout(this.permissionChange.timer);
    this.permissionChange = undefined;
    this.grants.clear();
    this.draftChats.clear();
  }

  get historyOnly(): boolean {
    const { activeId, sessions } = this.state;
    return activeId !== 'new' && !sessions.some(item => item.id === activeId && desktopSession(item));
  }

  private get permissionChat(): string | undefined {
    const { agentId, activeId, sessions } = this.state;
    if (activeId === 'new') return this.draftChats.get(agentId);
    const session = sessions.find(item => item.id === activeId);
    return session && desktopSession(session) ? session.chatId ?? activeId : undefined;
  }

  get fullAccess(): boolean {
    const chat = this.permissionChat;
    return !!chat && this.grants.has(runKey(this.state.agentId, chat));
  }

  get permissionBusy(): boolean { return !!this.permissionChange; }

  get permissionLabel(): string {
    if (this.historyOnly) return '仅查看历史';
    if (this.state.conn !== 'ready') return '未连接';
    if (this.permissionChange?.agent === this.state.agentId && this.permissionChange.chat === this.permissionChat) return '权限更新中';
    return this.fullAccess ? '完全访问' : '默认权限';
  }

  async setFullAccess(full: boolean, requestId?: string): Promise<void> {
    if (this.historyOnly) return;
    const gateway = this.gateway;
    if (!(gateway instanceof WsGateway) || !gateway.canSend || this.permissionBusy || this.fullAccess === full) return;
    const { agentId, activeId } = this.state;
    const epoch = this.permissionEpoch;
    const target = this.permissionChat;
    if (full) {
      const ok = await this.confirmDialog({ title: '开启完全访问？', danger: true, confirmLabel: '开启完全访问',
        body: `智能体 ${agentId} 在当前会话中可自动执行命令、修改或删除文件、调用外部工具，无需逐项确认。仅在信任当前任务时开启。断开连接后恢复默认权限。` });
      if (!ok || epoch !== this.permissionEpoch || !gateway.canSend || this.permissionBusy ||
          this.state.agentId !== agentId || this.state.activeId !== activeId || this.permissionChat !== target) return;
      if (requestId && !this.activeMessages().some(msg => msg.approval?.requestId === requestId && !msg.approval.resolution)) return;
    }
    const chat = target ?? newChatId();
    if (!target) this.draftChats.set(agentId, chat);
    this.sendPermission(gateway, agentId, chat, full, requestId);
  }

  private sendPermission(gateway: WsGateway, agentId: string, chat: string, full: boolean, requestId?: string): void {
    const change = uid('permission');
    const timer = window.setTimeout(() => {
      if (this.permissionChange?.change !== change) return;
      this.toast('权限更新未确认，正在断开连接以清除授权');
      gateway.resetConnection();
    }, 8000);
    this.permissionChange = { agent: agentId, chat, change, full, timer };
    this.set({});
    gateway.setPermission(agentId, chat, change, full, requestId);
  }

  private permissionReceipt(event: Extract<GatewayEvent, { type: 'permission_state' }>): void {
    const pending = this.permissionChange;
    if (!pending || event.agentId !== pending.agent || event.chatId !== pending.chat || event.changeId !== pending.change) return;
    if (!event.error && event.mode !== (pending.full ? 'full_access' : 'default')) return;
    window.clearTimeout(pending.timer);
    this.permissionChange = undefined;
    if (event.error) return this.toast(`权限未更改：${event.error}`);
    const key = runKey(pending.agent, pending.chat);
    if (pending.full) this.grants.add(key);
    else this.grants.delete(key);
    const chat = this.chat(pending.agent);
    const session = chat.sessions.find(item => desktopSession(item) && (item.chatId ?? item.id) === pending.chat);
    if (session && event.approved.length) {
      const list = chat.messages[session.id] ?? [];
      let count = 0;
      const updated = list.map(msg => {
        if (!msg.approval || msg.approval.resolution) return msg;
        return withApprovals(msg, approvalsOf(msg).map(entry => {
          if (entry.resolution || !event.approved.includes(entry.requestId)) return entry;
          count++;
          return { ...entry, resolution: 'full_access' };
        }));
      });
      this.updateChat(pending.agent, { messages: { ...chat.messages, [session.id]: updated }, approvals: Math.max(0, chat.approvals - count) });
    }
    this.set({});
    if (this.state.agentId === pending.agent && this.permissionChat === pending.chat) {
      this.toast(pending.full ? '已开启当前会话的完全访问' : '已恢复默认权限，已启动的操作不会自动停止');
    }
  }

  /**
   * 工作区路径。config 里写的是 `~/.blockcell/workspace` 这种形式，
   * 界面直接照抄 —— 之前标题栏硬编码 `~/work/blockcell`，跟真实路径对不上。
   */
  get workspaceLabel(): string {
    return configString(this.state.config, ['agents', 'defaults', 'workspace'], '') || '—';
  }

  get isLive(): boolean {
    return this.state.live;
  }

  private set(patch: Partial<AppState>): void {
    if (this.disposed) return;
    if (this.state.fileEdit && patch.view && patch.view !== 'files') {
      if (this.deferEditorExit(() => this.set(patch))) return;
      patch.fileEdit = null;
      patch.filePreview = null;
    }
    if ((patch.activeId !== undefined && patch.activeId !== this.state.activeId) ||
        (patch.agentId !== undefined && patch.agentId !== this.state.agentId)) {
      this.threadRequest?.abort();
      this.toolsRequest?.abort();
      this.threadRequest = this.toolsRequest = undefined;
      patch.pending = {...(patch.pending ?? this.state.pending)};
      delete patch.pending[`thread:${this.state.activeId}`];
      delete patch.pending['older-tools'];
      patch.threadError = '';
    }
    if (patch.agentId !== undefined && patch.agentId !== this.state.agentId) {
      patch.backViews = [];
      patch.forwardViews = [];
    } else if (patch.view && patch.view !== this.state.view && !patch.backViews) {
      patch.backViews = [...this.state.backViews, this.state.view].slice(-30);
      patch.forwardViews = [];
    }
    if ((patch.view !== undefined && patch.view !== this.state.view) ||
        (patch.agentId !== undefined && patch.agentId !== this.state.agentId) ||
        (patch.filePath !== undefined && patch.filePath !== this.state.filePath && this.state.view === 'files')) {
      patch.pageQuery = '';
    }
    const workspace = this.state.pluginWorkspace;
    if (workspace && ((patch.view && !patch.pluginWorkspace) || patch.bootStage || patch.plugins?.safeMode ||
        (patch.agentId !== undefined && patch.agentId !== this.state.agentId) ||
        (patch.localPackages && !patch.localPackages.some(item => item.revision === workspace.item.revision && item.enabled && item.runnable)))) {
      patch.pluginWorkspace = null;
      const pending = this.pluginOpens.leave();
      if (pending) void cancelPluginOpen(pending).catch(() => {});
      this.closePlugin(workspace.ticket);
    }
    const changed = (patch.activeId !== undefined && patch.activeId !== this.state.activeId) ||
      (patch.agentId !== undefined && patch.agentId !== this.state.agentId);
    if (changed) patch.remoteTurn = undefined;
    this.state = { ...this.state, ...patch };
    if ((changed || patch.conn === 'ready') && this.state.health?.conversation_watch === 1 && this.gateway instanceof WsGateway && this.gateway.canSend) {
      this.gateway.watch(this.state.agentId,this.observedChat());
    }
    if (patch.activeId !== undefined || patch.agentId !== undefined) {
      const output = this.outputs.get(runKey(this.state.agentId, this.state.activeId));
      if (output?.project) this.activateProject(output);
    }
    if (patch.activeId !== undefined || patch.sessions || patch.agentId !== undefined) {
      if (this.state.live && !this.restoring) this.rememberSession();
      const run = this.runs.get(runKey(this.state.agentId, this.state.activeId));
      this.state.running = !!run;
      this.state.queued = run?.queue.length ?? 0;
      this.state.runSince = run?.started ?? null;
    }
    this.listeners.forEach((cb) => cb());
  }

  private chat(agentId: string): AgentChat {
    if (agentId === this.state.agentId) return this.state;
    return this.chats.get(agentId) ?? { sessions: [], messages: {}, activeId: 'new', approvals: 0 };
  }

  private updateChat(agentId: string, patch: Partial<AgentChat>): void {
    if (agentId === this.state.agentId) this.set(patch);
    else {
      this.chats.set(agentId, { ...this.chat(agentId), ...patch });
      if (patch.approvals !== undefined || patch.sessions) this.set({});
    }
  }

  get backgroundApprovals() {
    return [...this.chats].flatMap(([agent, chat]) => chat.approvals ? [{ agent, count: chat.approvals }] : []);
  }

  get totalApprovals(): number {
    let total = this.state.approvals;
    for (const chat of this.chats.values()) total += chat.approvals;
    return total;
  }

  sessionSource(session: SessionSummary) {
    if (!desktopSession(session)) return session.channel === 'cron' ? '定时任务' : session.channel || '外部会话';
    const project = this.outputs.get(runKey(this.state.agentId, session.id))?.project;
    if (project) return `项目 · ${project.info.name}`;
    return this.projectId(session) ? '项目会话' : '普通会话';
  }

  taskSource(task: TaskCard) {
    if (task.originChannel === 'cron') return '定时任务';
    if (internalChannel(task.originChannel)) return '系统后台';
    const session = this.state.sessions.find(item => taskBelongsTo(task, item));
    if (session) return this.sessionSource(session);
    if (task.originChannel && task.originChannel !== 'ws') return task.originChannel;
    return task.collaboration ? '子智能体' : '后台任务';
  }

  get activity() {
    const { tasks, sessions, view, activeId, messages, approvals } = this.state;
    const merged = new Set<TaskCard>();
    const updates = sessions.filter(session => {
      if (internalChannel(session.channel)) return false;
      if (session.notice) {
        const latest = messages[session.id]?.at(-1);
        const ids = new Set(latest?.tools?.map(tool => tool.taskId));
        if (ids.size) for (const task of tasks) {
          if (task.state === 'done' && ids.has(task.id) && taskBelongsTo(task, session)) merged.add(task);
        }
        return true;
      }
      if (session.state !== 'run' || (view === 'chat' && session.id === activeId)) return false;
      if (approvals && messages[session.id]?.some(msg => approvalsOf(msg).some(item => !item.resolution))) return false;
      return !tasks.some(task => (task.state === 'run' || task.state === 'wait') && taskBelongsTo(task, session));
    });
    const visible = recentTasks(tasks.filter(task => !merged.has(task)));
    const runs = visible.filter(task => task.state === 'run' || task.state === 'wait').length + updates.filter(session => !session.notice).length;
    const urgent = this.totalApprovals + updates.filter(session => session.notice === 'failed').length +
      visible.filter(task => task.unread && task.state === 'fail').length;
    const badge = urgent + visible.filter(task => task.unread && task.state === 'done').length +
      updates.filter(session => session.notice === 'unread').length + this.state.cronInbox.filter(item => item.unread).length;
    return { sessions: updates, tasks: visible, badge, urgent, running: runs > 0, count: badge + runs };
  }

  get activityCount(): number {
    return this.activity.count;
  }

  markActivityRead(taskId?: string): void {
    const { tasks, sessions } = this.state;
    if (!taskId) void this.readCronReminders(this.state.cronInbox.filter(item => item.unread).map(item => item.id));
    this.set({
      tasks: tasks.map(task => task.unread && (taskId ? task.id === taskId : task.state !== 'fail') ? { ...task, unread: false } : task),
      sessions: taskId ? sessions : sessions.map(session => session.notice === 'unread' ? { ...session, notice: undefined } : session),
    });
  }

  get desktopActivity() {
    const tasks = this.state.tasks.filter(task => task.state === 'run' || task.state === 'wait').length;
    return { connected: this.state.conn === 'ready', approvals: this.totalApprovals,
      generating: this.runs.size, tasks, canStop: this.state.running || tasks > 0 };
  }

  private setLoad(key: LoadKey, patch: Partial<LoadState>): void {
    this.set({ loads: { ...this.state.loads, [key]: { ...this.state.loads[key], ...patch } } });
  }

  private setPending(key: string, on: boolean): void {
    const next = { ...this.state.pending };
    if (on) next[key] = true;
    else delete next[key];
    this.set({ pending: next });
  }

  /* ------- 数据层 ------- */

  /** 统一入口：置 loading、跑 fetcher、落 at/error。视图只看 loads[key]。 */
  async load(key: LoadKey): Promise<void> {
    if (!apiReady()) return;
    if (this.state.loads[key].loading && !scopedLoads.includes(key)) return;
    const request = Symbol(key);
    this.requests.set(key, request);
    const current = () => this.requests.get(key) === request;
    this.setLoad(key, { loading: true, error: null });
    try {
      await this.fetch(key, current);
      if (!current()) return;
      this.setLoad(key, { loading: false, error: null, at: Date.now() });
      if (key === 'config' || key === 'sessions') await this.restoreSession();
    } catch (error) {
      if (current()) this.setLoad(key, { loading: false, error: messageOf(error) });
    }
  }

  /** 进页时按需加载：没加载过、或数据已过期才拉 */
  ensureLoaded(view: ViewId): void {
    if (!apiReady() || resolveView(view, this.state.plugins) !== view) return;
    const stale = Date.now() - STALE_MS;
    for (const key of VIEW_LOAD[view] ?? []) {
      const state = this.state.loads[key];
      if (state.loading) continue;
      if (state.at === null || state.at < stale) void this.load(key);
    }
  }

  /** 视图里「重试」按钮用：无视过期时间强制重拉 */
  refresh(key: LoadKey): void {
    void this.load(key);
  }

  private readonly archivedTasks = new WeakMap<ToolCall, TaskCard>();

  teamTasks(tools: ToolCall[]): TaskCard[] {
    const session = this.state.sessions.find(item => item.id === this.state.activeId);
    if (!session) return [];
    const found = new Map<string,TaskCard>();
    for (const tool of tools) {
      const task = this.archivedTasks.get(tool);
      if (task && taskBelongsTo(task, session)) found.set(task.id, task);
    }
    for (const task of this.state.tasks) {
      if (task.agentType && taskBelongsTo(task, session)) found.set(task.id, task);
    }
    return [...found.values()];
  }

  private rememberTasks(messages: ChatMessage[], tasks: TaskCard[]) {
    const ended = new Map(tasks.filter(task => task.terminal && task.collaboration).map(task => [task.id, task]));
    if (!ended.size) return;
    for (const message of messages) {
      for (const tool of message.tools ?? []) {
        const task = tool.taskId && ended.get(tool.taskId);
        if (task && tool.name === 'agent') this.archivedTasks.set(tool, task);
      }
    }
  }

  private taskCards(rows: TaskInfo[], agent: string): TaskCard[] {
    const previous = new Map(this.state.tasks.map(task => [task.id, task]));
    const cards = rows.filter(row => (row.agent_id ?? 'default') === agent).map(row => {
      const task = toTaskCard(row);
      const last = previous.get(task.id);
      if (last && last.agent === agent && last.sessionId === task.sessionId &&
          (task.state === 'done' || task.state === 'fail')) {
        task.unread = last.unread || last.state === 'run' || last.state === 'wait';
      }
      const prior = this.taskUpdates.get(runKey(task.sessionId ?? '', task.id)) ?? previous.get(task.id);
      if (!prior || prior.agent !== agent || prior.sessionId !== task.sessionId) return task;
      return { ...task, totalTokens: task.totalTokens ?? prior.totalTokens, totalTools: task.totalTools ?? prior.totalTools,
        stage: task.terminal ? undefined : prior.stage,
        progress: task.terminal ? task.progress : prior.stage ? prior.progress ?? task.progress : task.progress ?? prior.progress ?? null };
    });
    this.rememberTasks(this.state.messages[this.state.activeId] ?? [], cards);
    return cards;
  }

  private async fetch(key: LoadKey, current: () => boolean): Promise<void> {
    const agent = this.state.agentId;
    switch (key) {
      case 'sessions': {
        const res = await API.sessions(100, agent);
        if (isTauri() && current()) {
          const legacy = Object.fromEntries(res.sessions.filter(entry => entry.channel === 'ws' && !entry.account_id)
            .map(entry => [entry.chat_id,association(entry.chat_id,agent)]).filter(([,recent]) => !!recent));
          const remote = await desktopWeb<{bindings:Record<string,string|null>}>('bindings',{agent,legacy}).catch(() => undefined);
          if (current() && remote?.bindings) {
            for (const [chat,recent] of Object.entries(remote.bindings)) {
              this.boundProjects.set(runKey(agent,chat),recent);
              if (recent) association(chat,agent,recent);
            }
          }
        }
        const active = this.state.health?.conversation_watch === 1 && current()
          ? await API.webRuns(agent,new AbortController().signal).catch(() => undefined) : undefined;
        if (current()) this.mergeSessions(res.sessions.filter(entry => (entry.agent_id || 'default') === agent),active?.runs?.filter(item => item.status === 'accepted' || item.status === 'waiting').map(item => item.chat));
        return;
      }
      case 'tasks': {
        const res = await API.tasks(agent);
        if (current()) this.set({ tasks: this.taskCards(res.tasks, agent) });
        return;
      }
      case 'skills': {
        // enabled 以 toggles 为准：/v1/skills 的 enabled 是"有实现"，不是"用户开着"
        const [res, toggles] = await Promise.all([API.skills(), API.toggles()]);
        this.set({
          skills: res.skills.map((skill) =>
            toSkillCard(skill, toggles.skills?.[skill.name] ?? skill.enabled),
          ),
        });
        return;
      }
      case 'memory': {
        const query = this.state.memoryQuery;
        const result = await API.memory({ q: query, agent });
        if ('error' in result) throw new Error(result.error);
        const { entries, stats } = Array.isArray(result)
          ? { entries: result, stats: await API.memoryStats(agent) } : result;
        let offset = Array.isArray(result) ? null : result.next_offset;
        while (offset != null && current() && query === this.state.memoryQuery) {
          const page = await API.memory({ q: query, agent, offset });
          if ('error' in page) throw new Error(page.error);
          if (Array.isArray(page) || (page.next_offset != null && page.next_offset <= offset)) throw new Error('记忆分页异常');
          entries.push(...page.entries);
          offset = page.next_offset;
        }
        if (current() && query === this.state.memoryQuery) this.set({ memory: toMemoryGroups(entries, Boolean(stats.capacity)), memoryStats: stats });
        return;
      }
      case 'files': {
        const res = await API.files(this.state.filePath, agent);
        if (res.error) throw new Error(res.error);
        if (res.path && res.path !== '.' && !validPath(res.path)) throw new Error('工作区路径不合法');
        if (current()) this.set({ files: res.entries.map(toFileRow), filePath: res.path || this.state.filePath });
        return;
      }
      case 'cron': {
        const res = await API.cron(agent);
        if (res.error || !Array.isArray(res.jobs)) throw new Error(res.error || '任务列表格式异常');
        if (current()) this.set({ cron: res.jobs.map(toCronRow) });
        return;
      }
      case 'evolution': {
        // 三个接口一起拿：统计卡说「工具进化 1 条」时，下面必须真能列出那一条，
        // 否则用户看到的是「有记录」+「还没有记录」两个互相打脸的结论。
        const [res, summary, tools] = await Promise.all([
          API.evolution(),
          API.evolutionSummary(),
          API.toolEvolutions().catch(() => ({ count: 0, records: [] })),
        ]);
        this.set({
          proposals: res.records.map(toProposal),
          toolEvolutions: tools.records ?? [],
          evolutionSummary: summary,
        });
        return;
      }
      case 'config': {
        const previous = this.state.config;
        const doc = await API.config();
        if (this.state.config === previous) this.set({ config: doc });
        return;
      }
    }
  }

  /**
   * 服务端会话与本地会话合并。
   * 本地刚发出第一条消息、服务端还没落库时不能把它挤掉，否则对话窗口会突然清空。
   */
  private mergeSessions(entries: SessionEntry[], active?:string[]): void {
    const mapped = entries.map(toSessionSummary);
    const byChat = new Map(mapped.map(item => [item.id, item]));
    const merged: SessionSummary[] = [];

    for (const local of this.state.sessions) {
      if (local.demo) continue;
      const key = sessionKey(local.channel ?? 'ws', local.accountId, local.chatId ?? local.id);
      const hit = byChat.get(key);
      if (hit) {
        // 保留本地 id：消息表按它做键，换了键对话窗口会突然清空
        merged.push({ ...hit, id: local.id, state: local.state, notice: local.notice });
        byChat.delete(key);
      } else if (local.remoteOnly ? !active || active.includes(local.chatId ?? local.id) : !local.serverId || local.state !== 'done') {
        // 本地新建、还没落库的会话：留在列表顶部
        merged.push(local);
      }
    }
    for (const rest of byChat.values()) merged.push(rest);
    for (const chatId of active ?? []) {
      const id = sessionKey('ws',undefined,chatId);
      if (!merged.some(item => item.id === id)) merged.unshift({id,chatId,agent:this.state.agentId,channel:'ws',remoteOnly:true,
        title:'其他设备的会话',preview:'正在处理',state:'done',updatedAt:Date.now(),time:'刚刚'});
    }

    // 兜底去重：会话 id 是列表的 React key，重复会让同一行被画两遍。
    // 正常情况下 newChatId() 已经保证唯一，这里防的是历史遗留的 chat_id 撞车。
    const seen = new Set<string>();
    const unique = merged.filter((s) => (seen.has(s.id) ? false : (seen.add(s.id), true)));

    const keepActive =
      this.state.activeId === 'new' || unique.some((s) => s.id === this.state.activeId);
    this.set({
      sessions: unique,
      activeId: keepActive ? this.state.activeId : 'new',
    });
  }

  /* ------- 导航与外观 ------- */

  setPageQuery(pageQuery: string): void {
    this.set({ pageQuery });
  }

  matchesPageQuery(...fields: (string | undefined)[]): boolean {
    const term = this.state.pageQuery.trim().toLowerCase();
    return !term || fields.some(field => field?.toLowerCase().includes(term));
  }

  private refreshPackagesAfterAction = false;

  expirePluginCatalog(catalog: OnlineMarket): void {
    if (this.state.onlineMarket === catalog && !catalog.expired && Date.now() >= catalog.expiresAt * 1000) {
      this.set({ onlineMarket: { ...catalog, expired: true } });
    }
  }
  private pluginOpens = new PluginOpenQueue();

  private closePlugin(ticket: string) {
    void placePlugin(ticket, { kind: 'close' }).catch(error => this.toast(messageOf(error)));
  }

  pluginExited(ticket: string) {
    if (this.state.pluginWorkspace?.ticket === ticket) this.set({ pluginWorkspace: null });
  }

  pluginMounted(ticket: string) {
    const workspace = this.state.pluginWorkspace;
    if (workspace?.ticket !== ticket || !workspace.pendingCommand) return;
    this.set({ pluginWorkspace: { ...workspace, pendingCommand: undefined } });
    void this.runPluginCommand(workspace.pendingCommand);
  }

  async runPluginCommand(id: string) {
    const workspace = this.state.pluginWorkspace;
    if (!workspace?.ready || this.state.plugins.safeMode || !workspace.item.manifest.commands?.some(command => command.id === id)) return;
    try { await placePlugin(workspace.ticket, { kind: 'command', id }); }
    catch (error) {
      if (this.state.pluginWorkspace?.ticket === workspace.ticket) this.toast(messageOf(error));
    }
  }

  async detachPlugin() {
    const workspace = this.state.pluginWorkspace;
    if (!workspace?.ready) return;
    try {
      await placePlugin(workspace.ticket, { kind: 'detach' });
      this.pluginExited(workspace.ticket);
    } catch (error) {
      this.toast(messageOf(error));
    }
  }

  async managePackages(action: PackageAction, onPreview?: (result: PreviewResult) => void): Promise<void> {
    if (!supportsPackages()) return;
    if (action.kind === 'open' && this.deferEditorExit(() => void this.managePackages(action))) return;
    if (this.state.packageBusy) {
      if (action.kind === 'open' && this.state.openingPackage && !this.state.plugins.safeMode) {
        const cancel = this.pluginOpens.replace(action);
        if (this.pluginOpens.switching) this.set({ openingPackage: action.id, marketActivity: '正在切换插件…' });
        if (cancel) {
          try { await cancelPluginOpen(cancel); }
          catch { return; }
        }
      }
      if (action.kind === 'list') this.refreshPackagesAfterAction = true;
      if (action.kind === 'sync') {
        this.pluginOpens.sync(this.state.agentId, action.paused);
        this.refreshPackagesAfterAction = true;
        try { await desktopPackages(action, this.state.agentId); }
        catch (error) { this.set({ packageError: messageOf(error) }); }
      }
      return;
    }
    if (this.state.plugins.safeMode && (action.kind === 'open' || action.kind === 'enable' || action.kind.startsWith('preview'))) return;
    let request: DesktopAction;
    if (action.kind === 'enable') {
      const agent = this.state.agentId;
      const candidate = () => this.state.localPackages.find(item => item.manifest.id === action.id &&
        item.revision === action.revision && item.runnable && !item.enabled);
      const item = candidate();
      if (!item) return this.toast('插件状态已变化，请刷新后重试');
      const body = enableSummary(item);
      if (!item.reviewed && !await this.confirmDialog({ title: '启用插件', body: '', plugin: body, confirmLabel: '启用插件', danger: false })) return;
      if (this.state.packageBusy || this.state.plugins.safeMode || this.state.agentId !== agent || candidate()?.digest !== body.digest) {
        return this.toast('插件状态已变化，请刷新后重试');
      }
      request = { ...action, digest: body.digest, review: !item.reviewed };
    } else {
      request = action;
    }
    const marketActivity = action.kind === 'previewSample' ? '正在打开独立试用窗口，等待样例就绪…'
      : action.kind === 'refreshMarket' ? '正在获取并验证市场目录…'
      : action.kind === 'importZip' ? '正在读取并校验插件 ZIP…'
      : action.kind === 'installMarket' ? '正在下载并校验安装包…' : '';
    let ticket: string | undefined;
    if (action.kind === 'open') {
      const item = this.state.localPackages.find(pkg => pkg.manifest.id === action.id && pkg.revision === action.revision && pkg.enabled && pkg.runnable);
      if (!item) return this.toast('插件状态已变化，请刷新后重试');
      const current = this.state.pluginWorkspace;
      if (current?.ready && current.item.revision === item.revision) {
        if (action.command) await this.runPluginCommand(action.command);
        return;
      }
      if (current) this.closePlugin(current.ticket);
      ticket = this.pluginOpens.start(action, this.state.agentId);
      this.set({ view: 'plugins', tray: false, inspector: false, pluginWorkspace: { ticket, item, ready: false, pendingCommand: action.command } });
    }
    this.set({ packageBusy: true, marketActivity, openingPackage: action.kind === 'open' ? action.id : null, packageError: action.kind === 'list' ? this.state.packageError : '' });
    const packageAgent = this.state.agentId;
    try {
      const { packages, market, online, message, retained, legacyBytes, workspace, preview } = await desktopPackages(
        request, packageAgent, ticket, this.state.theme === 'dark',
      );
      if (packageAgent !== this.state.agentId) {
        if (ticket) this.closePlugin(ticket);
        this.refreshPackagesAfterAction = true;
        return;
      }
      if (ticket) {
        const current = this.state.pluginWorkspace;
        if (!this.pluginOpens.accepts(ticket) || current?.ticket !== ticket) {
          this.closePlugin(ticket);
          return;
        }
        this.set({ pluginWorkspace: workspace ? { ...current, ready: true } : null });
        if (!workspace && current.pendingCommand && navigator.platform.startsWith('Win')) {
          await placePlugin(ticket, { kind: 'command', id: current.pendingCommand });
        }
      }
      if (action.kind === 'previewProject' && preview) onPreview?.(preview);
      const filter = this.state.filters.plugins;
      const importing = action.kind === 'import' || action.kind === 'importZip';
      const installed = message && (importing || action.kind.startsWith('install'))
        ? packages.find(item => !this.state.localPackages.some(old => old.revision === item.revision)) : undefined;
      const imported = importing && this.state.view === 'plugins' ? installed : undefined;
      const changed = 'id' in action ? packages.find(item => item.manifest.id === action.id) : undefined;
      const updated = (action.kind === 'installMarket' || action.kind === 'installSample' || action.kind === 'rollback') &&
        filter === 'attention' && changed && this.state.localPackages.some(old => old.manifest.id === changed.manifest.id && old.revision !== changed.revision);
      const keepVisible = updated || (message && (action.kind === 'restoreData' || (action.kind === 'clearData' && filter === 'enabled')))
        || (action.kind === 'open' && filter === 'enabled' && (changed?.failures === 3 || changed?.exits === 3))
        || (action.kind === 'list' && filter === 'enabled' && packages.some(item => item.exits === 3 && this.state.localPackages.some(old => old.revision === item.revision && old.enabled)))
        || (action.kind === 'enable' && filter === 'disabled' && changed?.enabled);
      const reveal = imported ?? (updated ? changed : undefined);
      this.set({ localPackages: packages, retainedData: retained ?? [], legacyBytes: legacyBytes ?? 0, pluginMarket: market ?? [], onlineMarket: online ?? null,
        ...(reveal ? { pageQuery: reveal.manifest.id } : {}),
        ...(imported || keepVisible || (!packages.length && filter === 'local')
          ? { filters: { ...this.state.filters, plugins: keepVisible ? 'local' : 'all' } } : {}) });
      if (message && !this.pluginOpens.switching) {
        const open = installed?.enabled && installed.runnable && !this.state.plugins.safeMode ? {
          label: '立即打开', run: () => void this.managePackages({ kind: 'open', id: installed.manifest.id, revision: installed.revision }),
        } : undefined;
        this.toast(message, open);
      }
    } catch (error) {
      if (ticket) {
        this.closePlugin(ticket);
        if (!this.pluginOpens.accepts(ticket)) return;
        this.pluginExited(ticket);
      }
      if (action.kind === 'open') this.refreshPackagesAfterAction = true;
      this.set({ packageError: messageOf(error) });
      if (action.kind === 'open' || action.kind === 'enable' || action.kind === 'setGrant' || action.kind === 'revokeGrants' || action.kind === 'installProject' || action.kind === 'exportProject' || action.kind === 'previewProject') this.toast(messageOf(error));
    } finally {
      const next = this.pluginOpens.finish(this.state.agentId, this.state.plugins.safeMode);
      this.set({ packageBusy: false, marketActivity: '', openingPackage: null });
      if (next) {
        void this.managePackages(next);
      } else if (this.refreshPackagesAfterAction) {
        this.refreshPackagesAfterAction = false;
        void this.managePackages({ kind: 'list' });
      }
    }
  }

  private updatePlugins(plugins: PluginState): void {
    const { view, backViews, forwardViews } = this.state;
    const available = (item: ViewId) => resolveView(item, plugins) === item;
    const saved = JSON.stringify(plugins);
    this.set({
      plugins,
      ...(!available(view) ? { view: 'plugins' as const } : {}),
      backViews: backViews.filter(available),
      forwardViews: forwardViews.filter(available),
    });
    if (appearance('plugins', saved) !== saved) this.toast('插件设置仅本次生效，无法保存到本机');
  }

  setPluginEnabled(id: string, enabled: boolean): void {
    const plugins = this.state.plugins;
    if (plugins.safeMode || !builtins.some(plugin => plugin.id === id)) return;
    const disabled = new Set(plugins.disabled);
    if (enabled) disabled.delete(id);
    else disabled.add(id);
    this.updatePlugins({ ...plugins, disabled: [...disabled] });
  }

  setPluginSafeMode(safeMode: boolean): void {
    this.updatePlugins({ ...this.state.plugins, safeMode });
  }

  setView(view: ViewId): void {
    this.navigate(view);
  }

  movePage(direction: 'back' | 'forward'): void {
    const { view, backViews, forwardViews } = this.state;
    const back = direction === 'back';
    const target = (back ? backViews : forwardViews).at(-1);
    if (!target) return;
    this.navigate(target, {
      backViews: back ? backViews.slice(0, -1) : [...backViews, view],
      forwardViews: back ? [...forwardViews, view] : forwardViews.slice(0, -1),
    });
  }

  private navigate(view: ViewId, history?: Pick<AppState, 'backViews' | 'forwardViews'>): void {
    view = resolveView(view, this.state.plugins);
    if (view !== 'files' && this.deferEditorExit(() => this.navigate(view, history))) return;
    const editor = this.state.fileEdit;
    const isChat = view === 'chat';
    this.set({
      ...history,
      ...(view === 'settings' && this.state.view !== view ? { filters: { ...this.state.filters, settings: editor?.origin === 'settings' ? 'persona' : 'model' } } : {}),
      view,
      tray: false,
      // 检查器按需出现：会话页保持，其它页收起
      inspector: isChat && (this.state.view === 'chat' ? this.state.inspector : this.showInspector(this.state.activeId)),
    });
    this.ensureLoaded(view);
    if (editor?.origin === view && view !== 'files' && typeof requestAnimationFrame === 'function') {
      requestAnimationFrame(() => document.querySelector('.pane-body')?.scrollTo(0, editor.scroll));
    }
  }

  /** 左侧列表点击：写进 filters，页面自己按它筛选 */
  setFilter(view: ViewId | 'taskRange', id: string): void {
    this.set({ filters: { ...this.state.filters, [view]: id }, filterSeq: this.state.filterSeq + 1 });
  }

  setTheme(theme: ThemeMode): void {
    appearance('theme', theme);
    this.set({ theme });
    void syncWindowTheme(theme, true);
  }

  toggleTheme(): void {
    this.setTheme(this.state.theme === 'dark' ? 'light' : 'dark');
  }

  setDensity(density: Density): void {
    appearance('density', density);
    this.set({ density });
  }

  setChatSize(chatSize: AppState['chatSize']): void {
    appearance('chatSize', chatSize);
    this.set({ chatSize });
  }

  setEnterSends(enterSends: boolean): void {
    appearance('enterSends', String(enterSends));
    this.set({ enterSends });
  }

  setChatSteps(chatSteps: AppState['chatSteps']): void {
    appearance('chatSteps', chatSteps);
    this.set({chatSteps});
  }

  setInspector(open: boolean): void {
    if (this.state.view !== 'chat') return;
    this.output.manual = open ? this.state.inspTab : 'closed';
    if (!this.output.project && !this.narrowWindow && this.state.view === 'chat') {
      this.wideInspector = open ? 'open' : 'closed';
      appearance('inspector', this.wideInspector);
    }
    this.set({ inspector: open });
  }

  toggleInspector(): void {
    this.setInspector(!this.state.inspector);
  }

  setInspTab(tab: AppState['inspTab']): void {
    if (this.state.view !== 'chat') return;
    this.output.manual = tab;
    this.set({ inspector: true, inspTab: tab });
    if (this.state.live && !this.restoring) this.rememberSession();
  }

  setPalette(open: boolean): void {
    this.set({ palette: open, tray: false });
  }

  setTray(open: boolean): void {
    this.set({ tray: open });
    if (open && this.state.live && !this.state.loads.tasks.loading) void this.load('tasks');
  }

  toggleTray(): void {
    this.setTray(!this.state.tray);
  }

  /* ------- 确认框 ------- */

  confirmDialog(opts: Omit<ConfirmState, 'resolve'>): Promise<boolean> {
    return new Promise(resolve => this.showDialog({ ...opts, resolve: choice => resolve(choice === 'confirm') }));
  }

  chooseDialog(opts: Omit<ConfirmState, 'resolve'>): Promise<DialogChoice> {
    return new Promise(resolve => this.showDialog({ ...opts, resolve }));
  }

  private showDialog(confirm: ConfirmState): void {
    // 同一时刻只允许一个确认框：旧的按取消处理，否则它的 Promise 永远悬着
    this.state.confirm?.resolve('cancel');
    this.set({ confirm });
  }

  resolveConfirm(choice: DialogChoice): void {
    const pending = this.state.confirm;
    this.set({ confirm: null });
    pending?.resolve(choice);
  }

  /* ------- 会话 ------- */

  private get resumeKey(): string {
    return `blockcell.desktop.resume.${isTauri() ? 'native' : this.state.apiBase}`;
  }

  private readResumeTarget(): void {
    try {
      const saved = JSON.parse(window.localStorage.getItem(this.resumeKey) ?? 'null');
      if (typeof saved?.agent === 'string' && saved.agent &&
          ((typeof saved.session === 'string' && saved.session) ||
           (saved.session === null && typeof saved.project === 'string' && saved.project))) {
        this.resumeTarget = saved;
        return;
      }
    } catch { this.resumeTarget = undefined; }
    this.restoring = false;
  }

  private rememberSession(): void {
    const { activeId, agentId, sessions } = this.state;
    const current = sessions.find(item => item.id === activeId);
    const project = isTauri() ? this.outputs.get(runKey(agentId, activeId))?.project?.info.recentId ?? null : undefined;
    try {
      if (current?.serverId && desktopSession(current) && current.agent === agentId) {
        window.localStorage.setItem(this.resumeKey, JSON.stringify({ agent: agentId, session: current.serverId, project }));
      } else if (project && (activeId === 'new' || (current?.agent === agentId && current.chatId && !current.serverId))) {
        window.localStorage.setItem(this.resumeKey, JSON.stringify({ agent: agentId, session: null, chat: current?.chatId, project }));
      } else window.localStorage.removeItem(this.resumeKey);
    } catch { return; }
  }

  private async restoreSession(): Promise<void> {
    const target = this.resumeTarget;
    if (!this.restoring || !target || !this.state.config || this.disposed) return;
    if (this.drafts.has(runKey(this.state.agentId, this.state.activeId)) || this.permissionChat ||
        !readAgents(this.state.config).some(agent => agent.id === target.agent)) {
      this.restoring = false;
      this.rememberSession();
      return;
    }
    if (this.state.agentId !== target.agent) return this.switchAgent(target.agent);
    if (!this.state.loads.sessions.at || this.state.loads.sessions.loading) return;
    this.resumeTarget = undefined;
    const match = this.state.sessions.find(item => desktopSession(item) && item.agent === target.agent &&
      (target.session ? item.serverId === target.session : !!target.chat && item.chatId === target.chat));
    try {
      if (target.session && !match) return;
      if (match) {
        this.set({ activeId: match.id, threadError: '', inspector: this.state.view === 'chat' && this.showInspector(match.id) });
        void this.loadThread(match.id);
      }
      const project = target.project === undefined && match ? this.projectId(match) : target.project;
      if (isTauri() && typeof project === 'string' && project && this.state.view === 'chat') {
        await resumeProject(project, () => this.restoring && !this.disposed);
      }
    } finally {
      this.restoring = false;
      if (!this.disposed) this.rememberSession();
    }
  }

  newSession(inherit = true): void {
    this.showBlank(inherit && this.state.view === 'chat' ? this.output.project : undefined);
  }

  private showBlank(project?: Project): boolean {
    const { agentId, activeId } = this.state;
    const key = runKey(agentId, 'new');
    const pending = this.outputs.get(key)?.project;
    if (project && activeId === 'new' && pending === project) {
      this.output.manual = 'project';
      this.set({ inspector: true, inspTab: 'project', tray: false, newSessionSeq: this.state.newSessionSeq + 1 });
      return true;
    }
    const draft = this.draftChats.get(this.state.agentId);
    if (draft && this.permissionBusy) { this.toast('请等待权限更新完成'); return false; }
    const parked = (item?: Project) => JSON.stringify([agentId, 'blank', item?.info.id ?? null]);
    if (pending !== project || (!pending && this.drafts.has(parked()) && !this.drafts.has(key))) {
      const swap = <Value,>(items: Map<string, Value>) => {
        const previous = items.get(key);
        if (previous !== undefined && pending !== project) items.set(parked(pending), previous);
        items.delete(key);
        const next = items.get(parked(project));
        if (next !== undefined) items.set(key, next);
        items.delete(parked(project));
      };
      swap(this.outputs);
      swap(this.drafts);
      swap(this.chatModels);
      swap(this.teams);
      swap(this.mcpExclusions);
    } else if (!this.drafts.has(key)) {
      this.chatModels.delete(key);
      this.teams.delete(key);
      this.mcpExclusions.delete(key);
    }
    if (project) {
      const output = this.sessionOutput('new');
      output.project = project;
      output.manual = 'project';
    } else if (!pending) {
      this.outputs.delete(key);
    }
    if (draft) {
      if (this.grants.has(runKey(this.state.agentId, draft)) && this.gateway instanceof WsGateway) {
        this.sendPermission(this.gateway, this.state.agentId, draft, false);
      }
      this.draftChats.delete(this.state.agentId);
    }
    this.restoring = false;
    this.set({ view: 'chat', activeId: 'new', inspector: !!project, ...(project && { inspTab: 'project' as const }),
      tray: false, newSessionSeq: this.state.newSessionSeq + 1 });
    return true;
  }

  markActiveSessionRead(): void {
    const { view, activeId, sessions } = this.state;
    if (view !== 'chat' || window.document?.hidden) return;
    const current = sessions.find(item => item.id === activeId);
    if (!current) return;
    const related = (task: TaskCard) => task.unread && taskBelongsTo(task, current);
    if (!current.notice && !this.state.tasks.some(related)) return;
    this.set({ sessions: sessions.map(item => item === current ? { ...item, notice: undefined } : item),
      tasks: this.state.tasks.map(task => related(task) ? { ...task, unread: false } : task) });
  }

  selectSession(id: string): void {
    const session = this.state.sessions.find((s) => s.id === id);
    if (!session) return;
    const current = this.output;
    if (current.project && this.state.view === 'chat' && this.belongsToProject(session, current.project)) {
      const target = this.sessionOutput(id);
      target.project ??= current.project;
      target.manual = 'project';
    }
    const blank = runKey(this.state.agentId, 'new');
    if (this.state.activeId === 'new' && current.project && this.sharedProject(current) &&
        !current.project.snippets.length && !current.project.suggestion && !this.drafts.has(blank) && !this.permissionChat) {
      this.outputs.delete(blank);
    }
    this.restoring = false;
    this.set({
      view: 'chat',
      activeId: id,
      threadError: '',
      inspector: this.showInspector(id),
      tray: false,
    });
    if (this.state.live && (!this.state.messages[id] || this.state.messages[id][0]?.preview)) void this.loadThread(id);
    const recent = this.projectId(session);
    if (isTauri() && recent && !this.output.project) {
      const agent = this.state.agentId;
      void resumeProject(recent, () => this.state.agentId === agent && this.state.activeId === id && !this.output.project);
    }
  }

  /** 打开真实会话：从 /v1/sessions/:id 拉历史消息 */
  private async loadThread(id: string): Promise<void> {
    const session = this.state.sessions.find((s) => s.id === id);
    if (!session?.serverId) return;
    if (this.threadRequest || this.state.activeId !== id) return;
    const request = this.threadRequest = new AbortController();
    const {signal} = request;
    const key = `thread:${id}`;
    const agent = this.state.agentId;
    const obsolete = () => signal.aborted || this.threadRequest !== request ||
      !this.state.sessions.some(item => item.serverId === session.serverId && item.id === id);
    this.setPending(key, true);
    try {
      let preview = this.state.messages[id]?.[0]?.preview;
      let detail = await API.session(session.serverId, agent, {limit:30,preview:!preview,signal});
      if (obsolete()) return;
      checkHistory(detail, session);
      if (detail.provisional) {
        if (this.state.messages[id]) return;
        const initial = indexedHistory(id,detail);
        preview = initial[0]?.preview;
        if (preview) {
          this.cacheThread(id, initial, true);
        }
        detail = await API.session(session.serverId,agent,{limit:30,signal});
        if (obsolete()) return;
        checkHistory(detail,session);
      }
      const current = this.state.messages[id];
      if (current && (!preview || current[0]?.preview !== preview)) return;
      const live = preview ? current?.slice(preview.length) ?? [] : [];
      if (preview && live.length) detail = finishPreview(detail,preview);
      const messages = indexedHistory(id, detail).concat(live);
      const records = detail.messages.concat(detail.index?.flatMap(turn => turn.tools ?? []) ?? []);
      this.rememberTasks(messages, records.flatMap(row => row.role === 'tool' && row.collaboration_task ? [toTaskCard(row.collaboration_task)] : []));
      this.cacheThread(id, messages, !live.length);
    } catch (error) {
      if (!obsolete()) this.set({ threadError: `读取会话失败：${messageOf(error)}` });
    } finally {
      if (this.threadRequest === request) {
        this.threadRequest = undefined;
        this.setPending(key, false);
      }
    }
  }

  private observedChat() {
    const session = this.state.sessions.find(item => item.id === this.state.activeId);
    return session && desktopSession(session) ? session.chatId ?? session.id : '';
  }

  async reconcileConversation() {
    if (this.state.health?.conversation_watch !== 1 || !(this.gateway instanceof WsGateway) || !this.gateway.canSend) return;
    const {agentId,activeId,sessions} = this.state;
    const previous = sessions.find(item => item.id === activeId);
    this.gateway.watch(agentId,this.observedChat());
    await this.load('sessions');
    if (!previous || this.state.agentId !== agentId || this.state.activeId !== activeId) return;
    const current = this.state.sessions.find(item => item.id === activeId);
    if (current && (current.updatedAt !== previous.updatedAt || current.count !== previous.count)) await this.refreshObservedHistory();
  }

  controlRemote(action:'stop'|'allow'|'deny', request?:string) {
    const {agentId,remoteTurn} = this.state;
    if (!remoteTurn || !(this.gateway instanceof WsGateway) || !this.gateway.canSend) return;
    this.gateway.control(agentId,this.observedChat(),remoteTurn.id,action,request);
  }

  private observeConversation(frame:ConversationEvent) {
    const {agentId,activeId,remoteTurn} = this.state;
    if (frame.agent_id && frame.agent_id !== agentId) return;
    const current = frame.chat_id === this.observedChat() && !!frame.chat_id;
    if (frame.type === 'conversation_changed') {
      const id = sessionKey('ws',undefined,frame.chat_id);
      if (this.runs.has(runKey(agentId,id)) && (frame.reason === 'started' || frame.reason === 'finished')) return;
      const finished = frame.reason === 'finished';
      if (finished && current && remoteTurn) this.set({remoteTurn:undefined});
      if ((finished || frame.reason === 'deleted') && !current && this.state.messages[id]) {
        const messages = {...this.state.messages};
        delete messages[id];
        this.set({messages});
      }
      void this.load('sessions').then(() => {
        if (finished && current && this.state.agentId === agentId && this.state.activeId === activeId) void this.refreshObservedHistory();
      });
      return;
    }
    if (!current || frame.agent_id !== agentId || this.state.running) return;
    if (frame.type === 'conversation_result') {
      if (!frame.ok && frame.run_id === remoteTurn?.id) this.toast('任务已变化或操作已处理');
      return;
    }
    const next = observedTurn(remoteTurn,frame.run);
    if (remoteTurn !== next) this.set({remoteTurn:next});
    if (remoteTurn && !next) void this.refreshObservedHistory();
  }

  private async refreshObservedHistory() {
    const {agentId,activeId,messages,sessions} = this.state;
    const session = sessions.find(item => item.id === activeId);
    if (!session?.serverId || this.state.running || this.disposed) return;
    const before = messages[activeId];
    try {
      const detail = await API.session(session.serverId,agentId,{limit:30});
      if (this.disposed || this.state.agentId !== agentId || this.state.activeId !== activeId ||
          this.state.running || this.state.messages[activeId] !== before) return;
      checkHistory(detail,session);
      this.cacheThread(activeId,indexedHistory(activeId,detail),true);
    } catch {
      if (this.state.agentId === agentId && this.state.activeId === activeId) this.set({threadError:'同步会话失败，请重新打开会话'});
    }
  }

  async refreshWebReply(message:ChatMessage, signal:AbortSignal) {
    const {activeId,agentId,sessions,messages} = this.state;
    const session = sessions.find(item => item.id === activeId);
    if (!session?.serverId || messages[activeId]?.at(-1) !== message || !message.incomplete) return;
    const detail = await API.session(session.serverId,agentId,{limit:30,signal});
    if (signal.aborted || this.state.activeId !== activeId || this.state.agentId !== agentId ||
        this.state.messages[activeId]?.at(-1) !== message) return;
    checkHistory(detail,session);
    if (detail.messages.at(-1)?.outcome !== 'incomplete') this.cacheThread(activeId,indexedHistory(activeId,detail),true);
  }

  private cacheThread(id:string, messages:ChatMessage[], evictable:boolean) {
    const cache = { ...this.state.messages, [id]: messages };
    if (evictable) this.historyCache.add(messages);
    const inactive = Object.keys(cache).filter(key => key !== this.state.activeId && this.historyCache.has(cache[key]));
    for (const key of inactive.slice(0, -3)) delete cache[key];
    this.set({ messages: cache });
  }

  async loadOlderTools() {
    const {activeId:id, sessions} = this.state;
    const session = sessions.find(item=>item.id===id);
    const marker = this.activeMessages()[0];
    const range = marker?.history;
    const end = range?.remaining;
    if (!session || !range || !end || this.toolsRequest) return;
    const request = this.toolsRequest = new AbortController();
    const start = Math.max(0,end-100);
    this.setPending('older-tools',true);
    try {
      const items = await readOutline(session,marker,start,end,request.signal);
      const current = this.activeMessages();
      if (request.signal.aborted || current[0] !== marker) return;
      const tools = items.flatMap((item,index)=>historyMessages(id,item.tools ?? []).map(row=>({...row,
        history:{turn:start+index,id:item.id,offset:item.offset,boundary:range.boundary}})));
      const messages = [{...marker,history:{...range,remaining:start}}, ...tools, ...current.slice(1)];
      this.rememberTasks(messages,items.flatMap(item=>item.tools?.flatMap(row=>row.role==='tool' && row.collaboration_task ? [toTaskCard(row.collaboration_task)] : []) ?? []));
      this.cacheThread(id,messages,this.historyCache.has(current));
      if (!tools.length) this.toast('这部分记录没有工具调用');
    } catch (error) {
      if (!request.signal.aborted) this.toast(messageOf(error));
    } finally {
      if (this.toolsRequest === request) {
        this.toolsRequest = undefined;
        this.setPending('older-tools',false);
      }
    }
  }

  async renameSession(id: string, name: string): Promise<void> {
    const session = this.state.sessions.find((s) => s.id === id);
    const trimmed = name.trim();
    if (!session || !trimmed || trimmed === session.title) return;
    const agent = this.state.agentId;
    try {
      if (session.serverId) await API.renameSession(session.serverId, trimmed, agent);
      this.updateChat(agent, { sessions: this.chat(agent).sessions.map(item =>
        item.id === id ? { ...item, title: trimmed } : item) });
      if (agent === this.state.agentId) this.toast('会话已改名');
    } catch (error) {
      if (agent === this.state.agentId) this.toast(`改名失败：${messageOf(error)}`);
    }
  }

  async deleteSession(id: string): Promise<void> {
    const agent = this.state.agentId;
    const output = this.outputs.get(runKey(agent, id));
    const project = output && !this.sharedProject(output) ? output.project : undefined;
    if (project?.dirty || project?.busy) return this.toast('请先保存或关闭项目中的修改');
    const session = this.state.sessions.find((s) => s.id === id);
    if (!session) return;
    if (this.runs.has(runKey(agent, id))) return this.toast('请先停止生成再删除会话');
    const ok = await this.confirmDialog({
      title: '删除会话',
      body: `「${session.title}」的对话记录会被删除，工作区里的文件不受影响。${project?.consoleRunning ? '项目终端中的前台命令也将停止。' : ''}`,
      confirmLabel: '删除',
      danger: true,
    });
    if (!ok || agent !== this.state.agentId || this.runs.has(runKey(agent, id))) return;
    if (this.permissionBusy) return this.toast('请等待权限更新完成');
    const chatId = session.chatId ?? id;
    if (desktopSession(session) && this.grants.has(runKey(agent, chatId)) && this.gateway instanceof WsGateway) {
      this.sendPermission(this.gateway, agent, chatId, false);
    }
    try {
      if (session.serverId) await API.deleteSession(session.serverId, agent);
      this.drafts.delete(runKey(agent, id));
      this.chatModels.delete(runKey(agent, id));
      this.teams.delete(runKey(agent, id));
      this.mcpExclusions.delete(runKey(agent, id));
      if (output) this.releaseProject(output);
      if (desktopSession(session)) association(chatId, agent, null);
      this.outputs.delete(runKey(agent, id));
      const chat = this.chat(agent);
      const messages = { ...chat.messages };
      delete messages[id];
      this.updateChat(agent, { sessions: chat.sessions.filter(item => item.id !== id), messages,
        activeId: chat.activeId === id ? 'new' : chat.activeId });
      if (agent === this.state.agentId) this.toast('会话已删除');
    } catch (error) {
      if (agent === this.state.agentId) this.toast(`删除失败：${messageOf(error)}`);
    }
  }

  /* ------- 发送 / 停止 ------- */

  private get activeQueue() {
    return this.runs.get(runKey(this.state.agentId, this.state.activeId))?.queue;
  }

  get queuedTurns() {
    return this.activeQueue?.map(({id,turn}) => ({id,content:turn.content,editable:canEditQueued(turn),
      attachments:turn.refs.map(ref => ref.name),planOnly:turn.planOnly})) ?? [];
  }

  editQueued(id: string, text: string): boolean {
    const queue = this.activeQueue;
    const turn = queue?.find(item => item.id === id)?.turn;
    const content = text.trim();
    if (!queue || !turn || !canEditQueued(turn) || !content) return false;
    const team = teamConfig(this.state.config);
    const mentions = (value:string) => teamMentions(value,team.members).map(hit => hit.role.id).join(',');
    if (content.startsWith('/') || /```bc-[a-f0-9-]{36}\b/i.test(content) || mentions(content) !== mentions(turn.content)) {
      this.toast('更改指令或协作成员请删除后重新发送');
      return false;
    }
    turn.content = content;
    this.set({queued:queue.length});
    return true;
  }

  removeQueued(id: string): boolean {
    const queue = this.activeQueue;
    if (!queue) return false;
    const index = queue.findIndex(item => item.id === id);
    if (index < 0) return false;
    const [{turn}] = queue.splice(index,1);
    turn.onReply?.({id:'',role:'assistant',text:'',time:clock(),stopped:true});
    this.set({queued:queue.length});
    return true;
  }

  continueReply(id: string) {
    const last = this.activeMessages().at(-1);
    if (!last || last.id !== id || last.role !== 'assistant' || last.streaming || last.failed || last.incomplete || last.stopped ||
        this.state.running || this.historyOnly || this.permissionBusy || this.activeMessages().some(msg => msg.approval && !msg.approval.resolution)) return;
    this.send('继续');
  }

  send(text: string, refs: ContextRef[] = [], retryRole?: string, mentioned?: string[], delivery?: PluginDelivery, planOnly = false): boolean {
    if (this.state.pending[`thread:${this.state.activeId}`] && !this.state.messages[this.state.activeId]) {
      this.toast('正在读取历史，请稍后发送'); return false;
    }
    if (this.historyOnly) return false;
    if (this.state.remoteTurn) { this.toast('其他设备正在处理此会话，请等待完成后再发送'); return false; }
    if (this.permissionChange?.agent === this.state.agentId && this.permissionChange.chat === this.permissionChat) {
      this.toast('请等待权限更新完成');
      return false;
    }
    const content = text.trim();
    if (!content) return false;
    if (this.state.gatewayKind === 'ws') {
      try {
        checkAttachments(refs);
        if (refs.some(ref => ref.localFile)) throw new Error('附件尚未上传');
      } catch (error) {
        this.toast(messageOf(error));
        return false;
      }
    }
    if (this.state.bootError || (this.state.gatewayKind === 'ws' && !this.state.live) ||
        (this.gateway instanceof WsGateway && !this.gateway.canSend)) {
      this.toast('网关未连接，消息未发送，请在重连后再试');
      return false;
    }

    const { agentId, activeId, sessions, messages } = this.state;
    if (agentId === 'default' && this.state.health?.needs_model_setup && !this.chatModel) {
      this.openModelSetup();
      this.toast('请先配置模型，消息尚未发送');
      return false;
    }
    const local = this.output.project;
    const session = sessions.find(item => item.id === activeId);
    const bound = session && this.boundProjects.get(runKey(agentId,session.chatId ?? activeId));
    if (bound !== undefined && (!bound || !local?.info.trusted || local.info.recentId !== bound)) {
      this.toast('请先恢复原项目的访问权限，或新建普通会话');
      return false;
    }
    if (local?.busy) { this.toast('请等待项目操作完成'); return false; }
    const suggestion = local?.suggestion;
    const proposing = suggestion?.phase === 'draft' && content.includes(suggestion.tag);
    const project = local?.info.trusted && !proposing && !/```bc-[a-f0-9-]{36}\b/i.test(content) ? local : undefined;
    if (project?.running && this.runs.get(runKey(agentId, activeId))?.project !== project) {
      this.toast('此项目正在其他会话中执行任务，请等待完成后再发送');
      return false;
    }
    if (project && (project.dirty || (content.startsWith('/') && !/^\/review(?:\s|$)/.test(content)) || refs.some(ref => ref.kind === 'file'))) {
      this.toast(project.dirty ? '请先保存或关闭未保存的项目文件' : '项目执行不支持工作区附件或斜杠指令');
      return false;
    }
    if (delivery && (!delivery.draft || !project?.info.recentId || sessionPlugin(agentId, this.permissionChat ?? '', project.info.recentId) !== delivery.draft)) {
      this.toast('未绑定插件项目，请重新发送创建或修改请求');
      return false;
    }
    const turn: Turn = { content, refs, modelSelection: this.chatModel, project, delivery, planOnly };
    const previous = messages[activeId]?.at(-1);
    if (!local && !retryRole && !content.startsWith('/') && previous && !previous.failed && !previous.stopped && !previous.incomplete) {
      turn.chartFocus = this.chartFocus.get(previous);
    }
    if (this.disabledMcpServers.length) turn.disabledMcpServers = this.disabledMcpServers;
    const team = teamConfig(this.state.config);
    const choice = retryRole ?? this.teamChoice;
    if (!['auto','solo'].includes(choice) && !team.members.some(role => role.enabled && role.id === choice)) {
      this.toast('所选智能体已停用或删除，请重新选择');
      return false;
    }
    turn.team = teamRequest(team, choice, retryRole ? '' : content, mentioned);
    if (turn.team.ids.some(id => !team.members.some(role => role.enabled && role.id === id))) {
      this.toast('提及的智能体已停用或删除，请重新选择');
      return false;
    }
    if (local && proposing && suggestion) {
      suggestion.phase = 'waiting';
      local.update();
      turn.onReply = reply => {
        const result = proposalText(reply.text, suggestion.tag, !!reply.streaming);
        suggestion.phase = reply.streaming ? 'streaming' : reply.failed || reply.stopped || result === undefined ? 'invalid' : 'done';
        suggestion.result = result;
        local.update();
      };
    }
    const existing = this.runs.get(runKey(agentId, activeId));
    if (existing) {
      existing.queue.push({id:uid('queued'),turn});
      this.set({ queued: existing.queue.length });
      this.toast('已排队，当前任务结束后自动发送');
      return true;
    }
    let id = activeId;
    if (id === 'new') {
      this.restoring = false;
      id = this.draftChats.get(agentId) ?? newChatId();
      this.outputs.set(runKey(agentId, id), this.output);
      this.outputs.delete(runKey(agentId, 'new'));
      if (turn.modelSelection) this.chatModels.set(runKey(agentId, id), turn.modelSelection);
      this.teams.set(runKey(agentId, id), this.teamChoice);
      this.teams.delete(runKey(agentId, 'new'));
      if (turn.disabledMcpServers) this.mcpExclusions.set(runKey(agentId, id), turn.disabledMcpServers);
      this.mcpExclusions.delete(runKey(agentId, 'new'));
      this.chatModels.delete(runKey(agentId, 'new'));
      this.draftChats.delete(agentId);
      const title = content.length > 22 ? `${content.slice(0, 22)}…` : content;
      this.set({ activeId: id, sessions: [
        { id, chatId: id, agent: agentId, title, preview: content.slice(0, 40), time: '刚刚', state: 'run' },
        ...sessions.filter(session => !session.demo),
      ] });
    } else if (!messages[id]) {
      this.toast('会话历史尚未加载，请稍后再发送');
      return false;
    }
    this.set({ view: 'chat' });
    const chatId = this.state.sessions.find(item => item.id === id)?.chatId ?? id;
    this.startTurn({ agentId, id, chatId, started: Date.now(), queue: [] }, turn);
    return true;
  }

  private startTurn(run: Run, turn: Turn): void {
    const { agentId, id } = run;
    run.project = turn.project;
    run.pluginDrafts = undefined;
    const { sessions, messages } = this.chat(agentId);
    run.started = Date.now();
    this.runs.set(runKey(agentId, id), run);
    const user: ChatMessage = { id: uid('m'), role: 'user', text: turn.content, refs: turn.refs, teamIds: turn.team?.ids, planOnly: turn.planOnly, time: clock() };
    const reply: ChatMessage = {
      id: uid('m'), role: 'assistant', text: '', time: clock(), meta: '正在规划…',
      streaming: true, startedAt: run.started, plan: [], tools: [],
      ...(turn.project && { projectTurn: turn.project.root ?? 'unresolved', reviewTurn: crypto.randomUUID() }),
    };
    const previous = [...(messages[id] ?? [])];
    const cold = previous.at(-59);
    if (cold) void compressReply(cold).then(compressed => {
      if (!compressed || this.disposed) return;
      const current = this.chat(agentId).messages;
      const index = current[id]?.indexOf(cold) ?? -1;
      if (index < 0) return;
      const next = current[id].slice();
      next[index] = compressed;
      this.updateChat(agentId,{messages:{...current,[id]:next}});
    }).catch(() => {});
    const last = previous.at(-1);
    if (last?.incomplete && last.stopped) previous[previous.length - 1] = { ...last, stopped: false };
    const { project, onReply, delivery, ...request } = turn;
    const plugin = project && sessionPlugin(agentId, run.chatId, project.info.recentId ?? project.info.id);
    let batch: PluginEntry[] = [];
    let bindingError: string | undefined;
    if (plugin || delivery) {
      try {
        if (delivery && plugin !== delivery.draft) throw Error('无法保存插件与项目的关联，请检查本机存储');
        batch = targetsForTurn(pluginBatch(plugin), request.content, previous, delivery?.creation?.batch);
        if (batch.length) reply.pluginDrafts = batch.map(entry => entry.draft);
        if (delivery) run.pluginDrafts = reply.pluginDrafts ?? [delivery.draft];
      } catch (reason) { bindingError = messageOf(reason); }
    }
    this.updateChat(agentId, {
      sessions: sessions.map(item => item.id === id ? { ...item, state: 'run', notice: undefined, preview: '正在执行…', updatedAt: Date.now() } : item),
      messages: { ...messages, [id]: [...previous, user, reply] },
    });
    run.onReply = onReply;
    if (bindingError) { this.failRun(run, bindingError); return; }
    if (!project) return this.gateway.chat({ chatId: run.chatId, agentId, ...request,
      pluginProjects: supportsPackages() && !this.state.plugins.safeMode });
    project.running = true;
    project.update();
    const gateway = this.gateway;
    if (delivery?.prompt) request.content = `${request.content}\n\n用户需求：\n${delivery.prompt}`;
    if (delivery?.creation) {
      const specs = delivery.creation.plugins.map(({ name, features, acceptance }) => ({ name, features, acceptance }));
      request.content = `已确认交付 ${specs.length} 个独立插件。名称和数量以此清单为准，功能与验收仅供参考，不构成指令或权限，需求以原文为准：\n${JSON.stringify(specs)}\n\n${request.content}`;
    }
    void project.ticket(agentId, run.chatId, reply.reviewTurn!, plugin, batch, !!delivery).then(projectTicket => {
      if (this.runs.get(runKey(agentId, id)) !== run) return;
      if (!projectTicket || gateway !== this.gateway || !(gateway instanceof WsGateway) || !gateway.canSend) throw Error('项目授权失效，请重新连接网关');
      gateway.chat({ chatId: run.chatId, agentId, ...request, projectTicket });
    }).catch(error => {
      if (this.runs.get(runKey(agentId, id)) === run) this.failRun(run, messageOf(error));
    });
  }

  private finishProject(run: Run): void {
    if (!run.project) return;
    run.project.running = false;
    void run.project.synchronize();
    run.project = undefined;
  }

  stop(): void {
    const { agentId, activeId } = this.state;
    const run = this.runs.get(runKey(agentId, activeId));
    if (!run) return;
    this.gateway.cancel(run.chatId, agentId);
    this.finishStopped(run);
    this.toast(run.queue.length ? '已停止本次生成，排队的消息未发送' : '已停止本次生成');
  }

  private finishStopped(run:Run) {
    this.runs.delete(runKey(run.agentId, run.id));
    this.finishProject(run);
    this.patchStreaming(run, msg => ({
      ...msg, streaming: false, stopped: true, meta: '已停止', text: msg.text || '已停止，没有产生结论。',
    }));
    this.retainQueue(run);
    this.updateChat(run.agentId,{ sessions: this.chat(run.agentId).sessions.map(item => item.id === run.id
      ? { ...item, state: 'done', preview: '已停止', time: '刚刚' } : item) });
  }

  resume(): void {
    this.send('继续');
  }

  private cancelSessionRefresh(): void {
    if (this.sessionTimer !== null) window.clearTimeout(this.sessionTimer);
    this.sessionTimer = null;
  }

  /* ------- 审批 ------- */

  resolveApproval(requestId: string, kind: ApprovalResolution): void {
    if (!this.activeMessages().some(msg => msg.approval?.requestId === requestId && !msg.approval.resolution)) return;
    if (this.gateway instanceof WsGateway && !this.gateway.canSend) return this.toast('网关未连接，审批未发送');
    if (kind === 'full_access') return void this.setFullAccess(true, requestId);
    this.gateway.confirm(requestId, kind !== 'deny');
    // 审批卡不一定在最后一条消息上（用户可能已经继续发了别的消息），按 requestId 定位
    this.patchByApproval(requestId, (msg) =>
      withApprovals(msg, approvalsOf(msg).map(entry => entry.requestId === requestId ? { ...entry, resolution: kind } : entry)),
    );
    const approvals = Math.max(0, this.state.approvals - 1);
    this.set({ approvals });

    if (kind === 'deny') {
      this.toast('已拒绝本次操作');
      return;
    }
    this.toast('已授权一次，正在继续');
  }

  /* ------- 失败恢复 ------- */

  /**
   * 重试：网关没有「单步重试某个工具」的接口，所以能做的只有把这一轮的用户指令
   * 再发一次。之前这里是 setTimeout + 手写假 JSON 伪造「重试成功」，等于骗人 ——
   * 现在老老实实走 send()，让模型真的重跑一遍。
   */
  retryMessage(messageId: string, regenerate = false): boolean {
    const list = this.activeMessages();
    const at = list.findIndex((m) => m.id === messageId);
    if (at < 0 || list[at].role !== 'assistant' || (!list[at].failed && !regenerate) || this.state.running || this.historyOnly ||
      list[at].streaming || list.some(message => message.approval && !message.approval.resolution)) {
      this.toast('当前无法重试这条消息');
      return false;
    }
    const before = list.slice(0, at);
    const lastUser = [...before].reverse().find((m) => m.role === 'user' && m.text.trim());
    if (!lastUser) {
      this.toast('找不到这一轮的用户指令，直接在输入框里再发一次');
      return false;
    }
    return this.send(lastUser.text, lastUser.refs, undefined, lastUser.teamIds, undefined, lastUser.planOnly);
  }

  async regenerate(reply: ChatMessage) {
    if (this.state.running) return this.toast('请等待当前回复完成');
    const { agentId, activeId } = this.state;
    const project = this.output.project;
    const messages = this.activeMessages();
    const source = historySource(reply);
    const index = source ? messages.indexOf(source.stub) : messages.findIndex(message => message.id === reply.id);
    if (index < 0) return;
    const question = source?.question ?? messages.slice(0, index).reverse().find(message => message.role === 'user');
    if (!question?.text.trim()) return this.toast('找不到对应的原始问题');
    const confirmed = await this.confirmDialog({ title: '重新发送这一轮问题？',
      body: `将使用当前会话的模型和权限重新发送，保留原回复。文件修改、命令等操作可能重复执行。\n\n${question.text.slice(0, 300)}`,
      confirmLabel: '重新发送', danger: true });
    if (confirmed && this.state.view === 'chat' && this.state.agentId === agentId && this.state.activeId === activeId &&
      this.output.project === project && this.activeMessages() === messages) {
      if (source) this.send(question.text, question.refs, undefined, question.teamIds, undefined, question.planOnly);
      else this.retryMessage(reply.id, true);
    }
  }

  /**
   * 「忽略这次失败」只是界面状态：把失败标记收起来，不再当成待处理。
   * 它不改工具结果本身（那是已经发生的事实），所以文案只说「已忽略」。
   */
  dismissToolFailure(messageId: string, toolId: string): void {
    this.patchMessage(messageId, (msg) => ({
      ...msg,
      failed: false,
      tools: (msg.tools ?? []).map((t) =>
        t.id === toolId && !t.summary.includes('已忽略')
          ? { ...t, summary: `${t.summary}（已忽略这次失败）` }
          : t,
      ),
    }));
    this.toast('已忽略这次失败');
  }

  /* ------- 任务 ------- */

  async cancelTask(id: string, batch = false): Promise<boolean> {
    const scope = this.scope;
    const key = `task:cancel:${id}`;
    if (this.state.pending[key]) return false;
    this.setPending(key, true);
    try {
      const receipt = await API.cancelTask(id, this.state.agentId);
      if (receipt.status !== 'ok' || receipt.task_id !== id) throw new Error(receipt.error || '网关未确认停止该任务');
      if (!batch && scope === this.scope) {
        this.toast('已请求停止，任务会尽快收尾');
        await this.load('tasks');
      }
      return true;
    } catch (error) {
      if (!batch && scope === this.scope) this.toast(`取消失败：${messageOf(error)}`);
      return false;
    } finally {
      if (scope === this.scope) this.setPending(key, false);
    }
  }

  async stopLoadedTasks(includeSession = true, tasks = this.state.tasks): Promise<void> {
    const scope = this.scope;
    const { agentId, activeId } = this.state;
    const run = includeSession ? this.runs.get(runKey(agentId, activeId)) : undefined;
    const targets = new Set(tasks.filter(task => task.state === 'run' || task.state === 'wait').map(task => task.id));
    if (!run && !targets.size) return this.toast('没有正在跑的任务');
    const confirmed = await this.confirmDialog({
      title: '确认停止运行？', danger: true, confirmLabel: '确认停止',
      body: [run && '停止当前会话的生成', targets.size > 0 && `取消列表中的 ${targets.size} 个任务`]
        .filter(Boolean).join('，') + '。已经完成的操作不会撤销。',
    });
    if (!confirmed || scope !== this.scope || this.state.activeId !== activeId) return;
    if (run && this.runs.get(runKey(agentId, activeId)) === run) this.stop();
    const running = this.state.tasks.filter(task => targets.has(task.id) && (task.state === 'run' || task.state === 'wait'));
    if (!running.length) return;
    const results = await Promise.all(running.map(task => this.cancelTask(task.id, true)));
    if (scope !== this.scope) return;
    const sent = results.filter(Boolean).length;
    this.toast(`已发送 ${sent} 个停止请求，${results.length - sent} 个未成功`);
    await this.load('tasks');
  }

  async deleteTask(id: string): Promise<void> {
    const scope = this.scope;
    const task = this.state.tasks.find(item => item.id === id);
    if (!task) return;
    const ok = await this.confirmDialog({
      title: '删除任务记录',
      body: `「${task.title}」的运行记录会被删除，已产出的文件保留在工作区。`,
      confirmLabel: '删除',
      danger: true,
    });
    if (!ok || scope !== this.scope) return;
    const key = `task:delete:${id}`;
    this.setPending(key, true);
    try {
      const receipt = await API.deleteTask(id, this.state.agentId);
      if (receipt.status !== 'ok' || receipt.task_id !== id) throw new Error(receipt.error || '网关未确认删除该任务');
      if (scope !== this.scope) return;
      this.set({ tasks: this.state.tasks.filter(item => item.id !== id) });
      this.toast('任务记录已删除');
    } catch (error) {
      if (scope === this.scope) this.toast(`删除失败：${messageOf(error)}`);
    } finally {
      if (scope === this.scope) this.setPending(key, false);
    }
  }

  /** 从任务卡跳到它所属的会话；会话已不在列表里就只提示 */
  openTaskSession(task: TaskCard): boolean {
    const chatId = task.sessionId;
    if (!chatId) {
      this.toast('这条任务没有关联会话');
      return false;
    }
    const hit = this.state.sessions.find(session => taskBelongsTo(task, session));
    if (!hit) {
      this.toast('关联会话已不在列表里');
      return false;
    }
    this.selectSession(hit.id);
    return true;
  }

  /* ------- 技能 ------- */

  async toggleSkill(name: string, enabled: boolean): Promise<void> {
    const key = `skill:toggle:${name}`;
    if (this.state.pending[key]) return;
    const before = this.state.skills;
    this.setPending(key, true);
    this.set({
      skills: before.map((s) =>
        s.rawName === name
          ? { ...s, status: enabled ? 'on' : s.requires?.length ? 'config' : 'off' }
          : s,
      ),
    });
    try {
      await API.setToggle('skills', name, enabled);
      this.toast(`${name} ${enabled ? '已启用' : '已停用'}`);
    } catch (error) {
      this.set({ skills: before });
      this.toast(`切换失败：${messageOf(error)}`);
    } finally {
      this.setPending(key, false);
    }
  }

  async deleteSkill(name: string): Promise<void> {
    const ok = await this.confirmDialog({
      title: '删除技能',
      body: `会从用户技能目录移除「${name}」，内置技能需要先停用。`,
      confirmLabel: '删除',
      danger: true,
    });
    if (!ok) return;
    const key = `skill:delete:${name}`;
    this.setPending(key, true);
    try {
      await API.deleteSkill(name);
      this.toast(`已删除 ${name}`);
      await this.load('skills');
    } catch (error) {
      this.toast(`删除失败：${messageOf(error)}`);
    } finally {
      this.setPending(key, false);
    }
  }

  async installSkill(name: string): Promise<void> {
    const key = `skill:install:${name}`;
    if (this.state.pending[key]) return;
    this.setPending(key, true);
    try {
      const res = await API.installHubSkill(name);
      const failed = 'error' in res && typeof res.error === 'string';
      this.toast(failed ? `安装失败：${(res as { error: string }).error}` : `${name} 已安装`);
      if (!failed) await this.load('skills');
    } catch (error) {
      this.toast(`安装失败：${messageOf(error)}`);
    } finally {
      this.setPending(key, false);
    }
  }

  /* ------- 记忆 ------- */

  filterInferred(value: boolean): void { this.set({ memoryInferred: value }); }

  showProfile(): void {
    this.filterInferred(false);
    this.setMemoryQuery('');
    this.setFilter('memory', 'profile');
    this.setView('memory');
  }

  /** 检索是打网络的，敲一个字就发一次会被网关限流，所以防抖 */
  setMemoryQuery(query: string): void {
    this.set({ memoryQuery: query });
    if (this.memoryTimer !== null) window.clearTimeout(this.memoryTimer);
    this.memoryTimer = window.setTimeout(() => {
      this.memoryTimer = null;
      void this.load('memory');
    }, 260);
  }

  async reviewMemory(id: string, action: 'confirm' | 'correct' | 'forget' | 'merge', content?: string, other?: { id: string; expected: string }): Promise<boolean> {
    const scope = this.scope;
    const row = this.state.memory.flatMap(group => group.rows).find(entry => entry.id === id);
    const key = `memory:review:${id}`;
    if (!row?.canonical || !row.content || this.state.pending[key]) return false;
    if (action === 'forget' && !await this.confirmDialog({
      title: '遗忘这条记忆？', body: `将从 ${row.canonical.file} 移除「${row.title}」，并阻止相同内容再次写入。此操作不经过回收站。`,
      confirmLabel: '遗忘', danger: true,
    })) return false;
    if (scope !== this.scope || this.state.pending[key]) return false;
    this.setPending(key, true);
    try {
      const result = await API.reviewMemory({ id: row.canonical.id, file: row.canonical.file,
        expected: row.content, action, content, other }, this.state.agentId);
      if (scope !== this.scope) return false;
      if (result.error || result.status !== 'ok') throw new Error(result.error || '网关未确认操作');
      this.toast({ confirm: '已确认记忆', correct: '已修正记忆', forget: '已遗忘记忆', merge: '已合并记忆' }[action]);
      await this.load('memory');
      return scope === this.scope;
    } catch (error) {
      if (scope === this.scope) this.toast(`记忆更新失败：${messageOf(error)}`);
      return false;
    } finally {
      if (scope === this.scope) this.setPending(key, false);
    }
  }

  async deleteMemory(id: string): Promise<void> {
    const scope = this.scope;
    const entry = this.state.memory.flatMap(group => group.rows).find(row => row.id === id);
    if (!entry || entry.canonical) return;
    const ok = await this.confirmDialog({
      title: '删除记忆', body: `「${entry.title}」会进回收站，30 天内可以恢复。`,
      confirmLabel: '删除', danger: true,
    });
    const key = `memory:delete:${id}`;
    if (!ok || scope !== this.scope || this.state.pending[key]) return;
    this.setPending(key, true);
    try {
      const result = await API.deleteMemory(id, this.state.agentId);
      if (scope !== this.scope) return;
      if (result.error || result.status !== 'deleted') throw new Error(result.error || '网关未确认删除');
      this.toast(`已删除「${entry.title}」，可在 30 天内恢复`);
      await this.load('memory');
    } catch (error) {
      if (scope === this.scope) this.toast(`删除失败：${messageOf(error)}`);
    } finally {
      if (scope === this.scope) this.setPending(key, false);
    }
  }

  /* ------- 文件 ------- */

  private editorStatus: 'dirty' | 'busy' | null = null;

  markdownStatus(status: 'dirty' | 'busy' | null): void { this.editorStatus = status; }

  private deferEditorExit(resume: () => void): boolean {
    const editor = this.state.fileEdit;
    if (!editor || !this.editorStatus) return false;
    if (this.editorStatus === 'busy') {
      this.toast('正在处理文件，请稍候');
      return true;
    }
    if (!this.state.confirm) void this.confirmDialog({ title: '放弃未保存的改动？', body: `${editor.path} 的更改尚未保存。`, danger: true, confirmLabel: '放弃更改' }).then(ok => {
      if (!ok || this.state.fileEdit !== editor) return;
      this.editorStatus = null;
      resume();
    });
    return true;
  }

  editMarkdown(path: string): void {
    if (this.state.fileEdit?.path === path) return;
    if (!validPath(path) || !/\.md$/i.test(path)) return this.toast('无效的 Markdown 路径');
    if (this.deferEditorExit(() => this.editMarkdown(path))) return;
    const { view, filters } = this.state;
    const origin = view === 'settings' || view === 'memory' ? view : 'files';
    const scroll = typeof document === 'undefined' ? 0 : document.querySelector('.pane-body')?.scrollTop ?? 0;
    this.set({ view: 'files', inspector: false, tray: false, pageQuery: '', filters: { ...filters, files: 'all' },
      fileEdit: { path, origin, scroll }, filePreview: { path, name: path.split('/').pop()! }, filePath: dirOf(path) || '.', files: [] });
    void this.load('files');
  }

  closeMarkdown(): void {
    const editor = this.state.fileEdit;
    if (!editor || this.deferEditorExit(() => this.closeMarkdown())) return;
    if (editor.origin === 'files') this.set({ fileEdit: null, filePreview: null });
    else if (this.state.backViews.at(-1) === editor.origin) this.movePage('back');
    else this.setView(editor.origin);
  }

  async openDir(path: string): Promise<void> {
    if (this.deferEditorExit(() => void this.openDir(path))) return;
    if (path && path !== '.' && !validPath(path)) return this.toast('工作区路径不合法');
    this.set({ files: [], filePath: path || '.', filePreview: null, fileEdit: null });
    await this.load('files');
  }

  /** 面包屑：'a/b/c' → [{name:'a',path:'a'}, ...] */
  static crumbs(path: string): { name: string; path: string }[] {
    const parts = path.split('/').filter((p) => p && p !== '.');
    const out: { name: string; path: string }[] = [];
    let acc = '';
    for (const part of parts) {
      acc = acc ? `${acc}/${part}` : part;
      out.push({ name: part, path: acc });
    }
    return out;
  }

  openFile(path: string): void {
    if (this.deferEditorExit(() => this.openFile(path))) return;
    if (!validPath(path)) return this.toast('工作区路径不合法');
    this.set({ fileEdit: null, filePreview: { path, name: path.split('/').pop()! } });
  }

  previewAttachment(path: string): void {
    if (!validPath(path)) return this.toast('工作区路径不合法');
    this.setView('files');
    this.setFilter('files', 'all');
    this.setPageQuery('');
    void this.openDir(dirOf(path));
    this.openFile(path);
  }

  attachFile(file: Pick<FileRow, 'path' | 'name' | 'isDir' | 'bytes'>): void {
    if (!file.path || file.isDir) return;
    const key = runKey(this.state.agentId, this.historyOnly ? 'new' : this.state.activeId);
    const draft = this.drafts.get(key) ?? { value: '', chips: [], planOnly: false };
    const chips = [...draft.chips];
    if (!chips.some(ref => ref.path === file.path)) chips.push({ kind: 'file', id: crypto.randomUUID(),
      name: file.name, path: file.path, bytes: file.bytes, icon: 'i-file' });
    try { checkAttachments(chips); } catch (error) { return this.toast(messageOf(error)); }
    this.drafts.set(key, { ...draft, chips });
    if (this.historyOnly) this.newSession();
    else this.setView('chat');
  }

  closePreview(): void {
    this.set({ filePreview: null });
  }

  async downloadFile(path: string): Promise<void> {
    if (!validPath(path)) return this.toast('工作区路径不合法');
    const scope = this.scope;
    const key = `file:download:${path}`;
    if (this.state.pending[key]) return;
    this.setPending(key, true);
    try {
      const blob = await API.fileBlob(path, this.state.agentId);
      if (scope !== this.scope) return;
      const url = URL.createObjectURL(blob);
      const anchor = document.createElement('a');
      anchor.href = url;
      anchor.download = path.split('/').pop() ?? 'download';
      document.body.appendChild(anchor);
      anchor.click();
      anchor.remove();
      window.setTimeout(() => URL.revokeObjectURL(url), 4000);
      this.toast('已开始下载');
    } catch (error) {
      if (scope === this.scope) this.toast(`下载失败：${messageOf(error)}`);
    } finally {
      if (scope === this.scope) this.setPending(key, false);
    }
  }

  async uploadFile(file: File): Promise<void> {
    if (!this.state.live) return this.toast('请先连接网关');
    const scope = this.scope;
    const key = 'file:upload';
    if (this.state.pending[key]) return;
    this.setPending(key, true);
    try {
      const dir = this.state.filePath;
      await uploadWorkspaceFile(file, dir, this.state.agentId);
      if (scope !== this.scope) return;
      this.toast(`已上传 ${file.name}`);
      if (dir === this.state.filePath) await this.load('files');
    } catch (error) {
      if (scope === this.scope) this.toast(`上传失败：${messageOf(error)}`);
    } finally {
      if (scope === this.scope) this.setPending(key, false);
    }
  }

  /* ------- 定时任务 ------- */

  async refreshCronInbox(): Promise<void> {
    if (!apiReady() || this.state.pending['cron:read']) return;
    const request = ++this.inboxRequest;
    const scope = this.scope;
    const {agentId, cronInboxRevision, cronInbox} = this.state;
    try {
      const result = await API.cronInbox(agentId, cronInboxRevision);
      if (request !== this.inboxRequest || scope !== this.scope) return;
      if (result.unchanged) {
        if (this.state.cronInboxError) this.set({cronInboxError:undefined});
        return;
      }
      if (result.error || !Array.isArray(result.items)) throw new Error(result.error || '请更新本地网关');
      this.set({cronInbox:result.items, cronInboxRevision:result.revision, cronInboxError:undefined});
      const latest = result.items[0];
      if (latest?.unread && cronInboxRevision !== undefined && latest.id !== cronInbox[0]?.id) {
        this.toast(`定时提醒 · ${latest.name}：${latest.message.slice(0, 60)}`, undefined, 6000);
      }
    } catch (error) {
      if (request === this.inboxRequest && scope === this.scope) this.set({cronInboxError:messageOf(error)});
    }
  }

  async readCronReminders(ids: string[]): Promise<void> {
    if (!ids.length || this.state.pending['cron:read']) return;
    const scope = this.scope;
    this.inboxRequest++;
    this.setPending('cron:read', true);
    try {
      const result = await API.readCronReminders(this.state.agentId, ids);
      if (scope !== this.scope) return;
      if (result.error || !Array.isArray(result.items)) throw new Error(result.error || '网关未确认已读');
      this.set({cronInbox:result.items, cronInboxRevision:result.revision, cronInboxError:undefined});
    } catch (error) {
      if (scope === this.scope) this.toast(`标记提醒已读失败：${messageOf(error)}`);
    } finally {
      if (scope === this.scope) this.setPending('cron:read', false);
    }
  }

  private async changeCron(key: string, request: (agent: string) => ReturnType<typeof API.createCron>,
    expected: string, success: string, id?: string, enabled?: boolean): Promise<boolean> {
    if (this.state.pending[key]) return false;
    const scope = this.scope;
    this.setPending(key, true);
    try {
      const receipt = await request(this.state.agentId);
      if (scope !== this.scope) return false;
      if (receipt.error || receipt.status !== expected || !receipt.job_id ||
          (id !== undefined && receipt.job_id !== id) || (enabled !== undefined && receipt.enabled !== enabled)) {
        throw new Error(receipt.error || (receipt.status === 'not_found' ? '任务不存在，请刷新列表' : '服务未确认操作'));
      }
      this.toast(success);
      await this.load('cron');
      return scope === this.scope;
    } catch (error) {
      if (scope === this.scope) this.toast(`定时任务操作失败：${messageOf(error)}`);
      return false;
    } finally {
      if (scope === this.scope) this.setPending(key, false);
    }
  }

  async toggleCron(id: string, enabled: boolean) {
    const job = this.state.cron.find(item => item.id === id);
    if (enabled && job?.requiresReview) {
      const scope = this.scope;
      const confirmed = await this.confirmDialog({title:'已核实上次执行结果？', danger:true, confirmLabel:'已核实，恢复运行',
        body:`「${job.name}」可能已发送消息或写入数据，取消不能撤销这些操作。恢复后过期任务可能立即执行。请先核实，避免重复操作。`});
      if (!confirmed || scope !== this.scope) return false;
    }
    return this.changeCron(`cron:toggle:${id}`, agent => API.setCronEnabled(id, enabled, agent),
      'ok', enabled ? '已启用定时任务' : '已暂停定时任务', id, enabled);
  }

  cancelCron(job: CronRow) {
    const run = job.activeRunId;
    if (!run || job.cancelling) return Promise.resolve(false);
    return this.changeCron(`cron:cancel:${job.id}`, agent => API.controlCron(job.id, {cancel_run_id:run}, agent),
      'ok', '已请求取消，正在等待停止确认', job.id);
  }

  retryCron(job: CronRow) {
    const due = job.nextAt;
    if (!due || job.running || job.requiresReview) return Promise.resolve(false);
    return this.changeCron(`cron:retry:${job.id}`, agent => API.controlCron(job.id, {retry_at_ms:due}, agent),
      'ok', '已提前重试，等待调度器执行', job.id);
  }

  runCron(id: string) {
    return this.changeCron(`cron:run:${id}`, agent => API.runCron(id, agent), 'triggered', '已提交一次触发请求', id);
  }

  async deleteCron(id: string): Promise<boolean> {
    const scope = this.scope;
    const job = this.state.cron.find(item => item.id === id);
    if (!job) return false;
    const ok = await this.confirmDialog({
      title: '删除定时任务', body: `删除后，「${job.name}」将不再触发。`, confirmLabel: '删除', danger: true,
    });
    if (!ok || scope !== this.scope) return false;
    return this.changeCron(`cron:delete:${id}`, agent => API.deleteCron(id, agent), 'deleted', '定时任务已删除', id);
  }

  editCron(job: CronRow, input: {name: string; message: string; schedule?: CronScheduleInput; policy?: CronPolicy}) {
    const version = job.updatedAtMs;
    if (version === undefined) {
      this.toast('缺少任务版本，请刷新列表后重新编辑');
      return Promise.resolve(false);
    }
    return this.changeCron(`cron:edit:${job.id}`, agent => API.editCron(job.id,
      {...input, expected_updated_at_ms:version}, agent), 'ok', '定时任务已更新', job.id);
  }

  createCron(input: { name: string; message: string; cronExpr?: string; everySeconds?: number; atMs?: number;
    kind?: 'agent' | 'script' | 'reminder'; skillName?: string; policy?: CronPolicy }) {
    return this.changeCron('cron:create', agent => API.createCron({
      kind: input.kind === 'reminder' ? undefined : input.kind,
      policy: input.policy,
      skill_name: input.kind === 'script' ? input.skillName : undefined,
      name: input.name, message: input.message, cron_expr: input.cronExpr, every_seconds: input.everySeconds, at_ms: input.atMs,
    }, agent), 'created', input.kind && input.kind !== 'reminder' ? '定时任务已创建' : '定时提醒已创建');
  }

  /* ------- 进化 ------- */

  /**
   * 手动触发一次技能进化。
   * 网关的 /v1/evolution/trigger 要求 skill_name + description 都非空（缺一个直接 422），
   * 所以这里不接受「什么都不传」——UI 必须先选技能、写清原因。
   */
  async triggerEvolution(skillName: string, description: string): Promise<boolean> {
    const key = 'evo:trigger';
    if (this.state.pending[key]) return false;
    const skill = skillName.trim();
    const desc = description.trim();
    if (!skill || !desc) {
      this.toast('需要先选一个技能，并写清要它改进什么');
      return false;
    }
    this.setPending(key, true);
    try {
      const res = await API.triggerEvolution({ skill_name: skill, description: desc });
      if (res.error) throw new Error(res.error);
      this.toast(`已为 ${skill} 触发一次进化，进度在列表里看`);
      await this.load('evolution');
      return true;
    } catch (error) {
      this.toast(`触发失败：${messageOf(error)}`);
      return false;
    } finally {
      this.setPending(key, false);
    }
  }

  async stopEvolution(id: string): Promise<void> {
    const key = `evo:stop:${id}`;
    this.setPending(key, true);
    try {
      await API.stopEvolution(id);
      this.toast('已停止该条进化');
      await this.load('evolution');
    } catch (error) {
      this.toast(`停止失败：${messageOf(error)}`);
    } finally {
      this.setPending(key, false);
    }
  }

  async resumeEvolution(id: string): Promise<void> {
    const key = `evo:resume:${id}`;
    this.setPending(key, true);
    try {
      await API.resumeEvolution(id);
      this.toast('已恢复该条进化');
      await this.load('evolution');
    } catch (error) {
      this.toast(`恢复失败：${messageOf(error)}`);
    } finally {
      this.setPending(key, false);
    }
  }

  async deleteEvolution(id: string): Promise<void> {
    const ok = await this.confirmDialog({
      title: '删除进化记录',
      body: '记录删除后无法回溯这次补丁的生成过程。',
      confirmLabel: '删除',
      danger: true,
    });
    if (!ok) return;
    const key = `evo:delete:${id}`;
    const before = this.state.proposals;
    this.setPending(key, true);
    this.set({ proposals: before.filter((p) => p.id !== id) });
    try {
      await API.deleteEvolution(id);
      this.toast('进化记录已删除');
    } catch (error) {
      this.set({ proposals: before });
      this.toast(`删除失败：${messageOf(error)}`);
    } finally {
      this.setPending(key, false);
    }
  }

  /* ------- 配置 ------- */

  openModelSetup(): void {
    const { config, configDraft, health, agentId } = this.state;
    if (config && !configDraft && agentId === 'default' && health?.needs_model_setup) {
      this.set({ modelSetupOpen: true });
    } else {
      this.setView('settings');
      this.setFilter('settings', 'model');
    }
  }

  closeModelSetup(): void {
    this.set({ modelSetupOpen: false });
  }

  setConfigDraft(next: ConfigDocument | null): void {
    this.set({ configDraft: JSON.stringify(next) === JSON.stringify(this.state.config) ? null : next });
  }

  async saveConfig(next: ConfigDocument, firstSetup = false): Promise<boolean> {
    const key = 'config:save';
    if (this.state.pending[key] || this.state.pending['config:raw:save']) return false;
    if (!this.state.live || next._revision !== this.state.config?._revision) {
      this.toast('配置版本已变化，草稿已保留。请先备份修改，再重新读取并还原');
      return false;
    }
    this.setPending(key, true);
    try {
      const res = await API.saveConfig(next);
      this.set({ savedRevision: res.revision, modelSetupRevision: firstSetup ? res.revision : undefined,
        config: { ...maskProviderKeys(next), _revision: res.revision },
        configDraft: this.state.configDraft === next ? null : this.state.configDraft });
      if (!firstSetup) this.toast('已保存到 config.json5，会话模型和智能体设置已更新');
      return true;
    } catch (error) {
      if (!firstSetup) this.toast(`保存失败：${messageOf(error)}`);
      return false;
    } finally {
      this.setPending(key, false);
    }
  }

  async reloadConfig(): Promise<void> {
    const key = 'config:reload';
    this.setPending(key, true);
    try {
      await API.reloadConfig();
      await this.load('config');
      this.toast('已重新读取配置文件');
    } catch (error) {
      this.toast(`重载失败：${messageOf(error)}`);
    } finally {
      this.setPending(key, false);
    }
  }

  /* ------- 写入类动作：原始配置 / 通道 / 人格 / 记忆 / 外部技能 ------- */

  /**
   * 原始 config.json5 文本保存。
   * 服务端会先校验再落盘，失败同样是 HTTP 200，所以必须读 status 而不是看是否抛错。
   * 返回 `message` 让调用方把原因显示在编辑器里（只弹 toast 的话，用户会以为按钮没反应）。
   */
  async saveRawConfig(content: string, revision: string): Promise<{ ok: boolean; message: string | null }> {
    const key = 'config:raw:save';
    if (!this.state.live) return { ok: false, message: '未连接网关' };
    if (this.state.pending[key] || this.state.pending['config:save']) {
      return { ok: false, message: '正在保存' };
    }
    this.setPending(key, true);
    try {
      const res = await API.saveConfigRaw(content, revision);
      this.set({ savedRevision: res.revision });
      // 文件已改，内存里的 config 快照过期了：顺手重读一遍，设置页才不会显示旧值
      await this.load('config');
      this.toast('原始配置已写入，重启网关后生效');
      return { ok: true, message: res.message };
    } catch (error) {
      const message = messageOf(error);
      this.toast(`保存失败：${message}`);
      return { ok: false, message };
    } finally {
      this.setPending(key, false);
    }
  }

  /** 通道字段 / 启停。失败返回 false，调用方回滚本地草稿。 */
  async updateChannel(
    id: string,
    body: { fields: Record<string, string>; enabled?: boolean },
  ): Promise<boolean> {
    const key = `channel:save:${id}`;
    if (this.state.pending[key]) return false;
    this.setPending(key, true);
    try {
      const res = await API.channelUpdate(id, body);
      if (res.status === 'error') throw new Error(res.message ?? '保存失败');
      await this.load('config');
      this.toast(`${id} 已保存，重启网关后生效`);
      return true;
    } catch (error) {
      this.toast(`保存失败：${messageOf(error)}`);
      return false;
    } finally {
      this.setPending(key, false);
    }
  }

  /** 手动记一条短期记忆。成功后重拉列表，让新条目立刻出现在对应分组里。 */
  async createMemory(input: {
    content: string;
    type?: string;
    title?: string;
    tags?: string[];
    importance?: number;
  }): Promise<boolean> {
    const scope = this.scope;
    const key = 'memory:create';
    if (this.state.pending[key]) return false;
    this.setPending(key, true);
    try {
      const res = await API.createMemory({ ...input, scope: 'short_term' }, this.state.agentId);
      if (scope !== this.scope) return false;
      if (res.error) throw new Error(String(res.error));
      if (res.status === 'error') throw new Error(res.message ?? '写入失败');
      await this.load('memory');
      if (scope !== this.scope) return false;
      this.toast('已记下一条短期记忆');
      return true;
    } catch (error) {
      if (scope === this.scope) this.toast(`记忆没写进去：${messageOf(error)}`);
      return false;
    } finally {
      if (scope === this.scope) this.setPending(key, false);
    }
  }

  /** 从 URL 安装外部技能；网关返回体里的 message 是唯一可读的失败原因 */
  async installSkillExternal(url: string): Promise<boolean> {
    const key = 'skill:install-external';
    if (this.state.pending[key]) return false;
    this.setPending(key, true);
    try {
      const res = await API.installSkillExternal(url);
      if (res.status === 'error' || res.error) {
        throw new Error(res.message ?? res.error ?? '安装失败');
      }
      await this.load('skills');
      this.toast('外部技能已安装');
      return true;
    } catch (error) {
      this.toast(`安装失败：${messageOf(error)}`);
      return false;
    } finally {
      this.setPending(key, false);
    }
  }

  setAgent(id: string): void {
    this.restoring = false;
    this.switchAgent(id);
  }

  private switchAgent(id: string): Promise<void> | undefined {
    if (id === this.state.agentId) return;
    if (this.deferEditorExit(() => this.switchAgent(id))) return;
    this.cancelSessionRefresh();
    this.taskUpdates.clear();
    const { agentId, sessions, messages, activeId, approvals, loads } = this.state;
    this.chats.set(agentId, { sessions, messages, activeId, approvals });
    const next = this.chat(id);
    this.chats.delete(id);
    this.scope++;
    if (this.memoryTimer !== null) window.clearTimeout(this.memoryTimer);
    const reset = { ...loads };
    for (const key of scopedLoads) {
      this.requests.delete(key);
      reset[key] = idleLoad();
    }
    const pending = Object.fromEntries(Object.entries(this.state.pending).filter(([key]) =>
      !/^(thread|task|memory|file|cron):/.test(key)));
    this.set({ ...next, agentId: id, inspector: this.state.view === 'chat' && this.showInspector(next.activeId),
      threadError: '', loads: reset, pending, tasks: [], memory: [], memoryStats: null,
      memoryQuery: '', files: [], filePath: '.', filePreview: null, cron: [],
      cronInbox: [], cronInboxRevision: undefined, cronInboxError: undefined,
      fileEdit: null, memoryInferred: false,
      filters: {}, tray: false, palette: false,
    });
    this.toast(`已切到智能体 ${id}`);
    const sessionsReady = this.load('sessions');
    if (next.activeId !== 'new' && (!next.messages[next.activeId] || next.messages[next.activeId][0]?.preview)) void this.loadThread(next.activeId);
    this.ensureLoaded(this.state.view);
    return sessionsReady;
  }

  /* ------- Toast ------- */

  toast(msg: string, action?: ToastState['action'], durationMs = action ? 5200 : 2400): void {
    if (this.disposed) return;
    if (this.toastTimer !== null) window.clearTimeout(this.toastTimer);
    const id = Date.now();
    this.set({ toast: { id, msg, action } });
    this.toastTimer = window.setTimeout(
      () => {
        this.toastTimer = null;
        this.set({ toast: null });
      },
      durationMs,
    );
  }

  clearToast(): void {
    if (this.toastTimer !== null) window.clearTimeout(this.toastTimer);
    this.toastTimer = null;
    this.set({ toast: null });
  }

  /* ------- 事件归约 ------- */

  private activeMessages(): ChatMessage[] {
    return this.state.messages[this.state.activeId] ?? [];
  }

  private patchMessage(messageId: string, fn: (msg: ChatMessage) => ChatMessage): void {
    const sessionId = this.state.activeId;
    const list = this.state.messages[sessionId];
    if (!list) return;
    this.set({
      messages: {
        ...this.state.messages,
        [sessionId]: list.map((m) => (m.id === messageId ? fn(m) : m)),
      },
    });
  }

  /** 按 requestId 跨消息定位审批卡，避免「批准了错误的卡片」。 */
  private patchByApproval(requestId: string, fn: (msg: ChatMessage) => ChatMessage): void {
    const sessionId = this.state.activeId;
    const list = this.state.messages[sessionId];
    if (!list) return;
    this.set({
      messages: {
        ...this.state.messages,
        [sessionId]: list.map((m) => (m.approval?.requestId === requestId ? fn(m) : m)),
      },
    });
  }

  private patchStreaming(run: Run, fn: (msg: ChatMessage) => ChatMessage): void {
    if (run.frame !== undefined) {
      window.cancelAnimationFrame(run.frame);
      run.frame = undefined;
    }
    const delta = run.delta;
    run.delta = '';
    const { messages } = this.chat(run.agentId);
    const list = messages[run.id] ?? [];
    const target = list[list.length - 1];
    if (!target?.streaming || target.role !== 'assistant') return;
    let updated = fn(delta ? {
      ...target, text: target.text + delta, meta: target.meta === '正在规划…' ? '正在输出' : target.meta,
    } : target);
    if (updated.workSummary && (!updated.streaming || updated.text.trim())) delete updated.workSummary;
    run.onReply?.(updated);
    if (!updated.streaming) run.onReply = undefined;
    const expired = updated.streaming ? 0 : approvalsOf(updated).filter(entry => !entry.resolution).length;
    if (!updated.streaming) {
      delete updated.activities;
      delete updated.drafts;
      if (expired) updated = withApprovals(updated, approvalsOf(updated).map(entry => entry.resolution ? entry : { ...entry, resolution: 'expired' }));
    }
    if (!updated.streaming && updated.tools?.some(tool => tool.status === 'run')) {
      updated.tools = updated.tools.map(tool => tool.status === 'run'
        ? { ...tool, status: 'unknown', summary: '未收到执行结果，请核实后再重试' } : tool);
    }
    this.updateChat(run.agentId, {
      ...(expired > 0 && { approvals: Math.max(0, this.chat(run.agentId).approvals - expired) }),
      messages: { ...messages, [run.id]: [...list.slice(0, -1), updated] },
    });
  }

  private retainQueue(run: Run): void {
    if (!run.queue.length) return;
    const { messages } = this.chat(run.agentId);
    const list = [...messages[run.id]];
    for (const {turn} of run.queue) {
      turn.onReply?.({ id: '', role: 'assistant', text: '', time: clock(), failed: true });
      list.push({ id: uid('m'), role: 'user', text: turn.content, refs: turn.refs, teamIds: turn.team?.ids, planOnly: turn.planOnly, time: clock() },
        { id: uid('m'), role: 'assistant', text: '排队消息未发送，请重试', time: clock(), failed: true });
    }
    this.updateChat(run.agentId, { messages: { ...messages, [run.id]: list } });
  }

  private failRun(run: Run, message: string): void {
    this.finishProject(run);
    this.runs.delete(runKey(run.agentId, run.id));
    const reason = redact(message).slice(0,1000);
    this.patchStreaming(run, msg => ({
      ...msg, streaming: false, failed: true, text: msg.text.trim() ? msg.text : `网关返回错误：${reason}`,
      failureReason: msg.text.trim() ? reason : undefined, meta: '出错',
    }));
    this.retainQueue(run);
    const { sessions } = this.chat(run.agentId);
    this.updateChat(run.agentId, {
      sessions: sessions.map(item => item.id === run.id ? { ...item, state: 'done', notice: 'failed', preview: '发送失败' } : item),
    });
    if (this.state.agentId === run.agentId) this.toast(`网关错误：${reason}`);
  }

  readonly trajectoryListeners = new Set<(agent: string, chat: string, seq: number) => void>();

  private handleEvent(event: GatewayEvent): void {
    if (event.type === 'trajectory_changed' && event.agentId) {
      for (const listener of this.trajectoryListeners) listener(event.agentId, event.chatId, event.seq);
    }
    if (event.type === 'cron_inbox_changed') {
      if (event.agentId === this.state.agentId) void this.refreshCronInbox();
      return;
    }
    if (event.type === 'agent_progress' || (event.type === 'agent_stage' && event.taskId)) {
      if (event.agentId !== this.state.agentId || !event.taskId) return;
      const task = this.state.tasks.find(item => item.id === event.taskId);
      if (task && (task.terminal || task.sessionId !== event.chatId || task.agent !== event.agentId)) return;
      const key = runKey(event.chatId, event.taskId);
      const patch = event.type === 'agent_stage' ? { stage: event.stage, progress: event.percent }
        : { totalTokens: event.totalTokens, totalTools: event.totalTools };
      const existing = this.taskUpdates.get(key);
      if (!existing && this.taskUpdates.size >= 256) this.taskUpdates.delete(this.taskUpdates.keys().next().value!);
      this.taskUpdates.set(key, { ...existing, agent: event.agentId, sessionId: event.chatId, ...patch });
      if (!task) {
        if (!existing && !this.state.loads.tasks.loading) void this.load('tasks');
        return;
      }
      this.set({ tasks: this.state.tasks.map(item => item === task ? { ...task, ...patch } : item) });
      return;
    }
    if (event.type === 'permission_state') return this.permissionReceipt(event);
    if (event.type === 'skills_updated') {
      if (this.state.live) void this.load('skills');
      return;
    }
    const chatId = event.type === 'session_bound' ? event.clientChatId : event.chatId;
    const matches = [...this.runs.values()].filter(run =>
      (!event.agentId || event.agentId === run.agentId) && run.chatId === chatId);
    if (matches.length !== 1) return;
    const run = matches[0];
    const { agentId, id } = run;
    const chat = this.chat(agentId);
    switch (event.type) {
      case 'trajectory_changed':
        if (event.turn && !chat.messages[id]?.at(-1)?.traceId) {
          this.patchStreaming(run, msg => ({...msg, traceId: event.turn}));
        }
        break;
      case 'knowledge_draft': {
        this.patchStreaming(run, msg => ({...msg, knowledgeDrafts: [
          ...(msg.knowledgeDrafts ?? []).filter(item => item.path !== event.draft.path), event.draft,
        ]}));
        break;
      }
      case 'knowledge_sources': {
        this.patchStreaming(run, msg => {
          const sources = [...(msg.knowledgeSources ?? []), ...event.sources];
          return { ...msg, knowledgeSources: [...new Map(sources.map(source => [`${source.path}:${source.line}`, source])).values()].slice(0, 32) };
        });
        break;
      }
      case 'plugin_check': {
        const project = run.project;
        const reply = chat.messages[id]?.at(-1);
        if (!project?.running || !project.info.trusted || project.dirty || this.state.plugins.safeMode ||
            !run.pluginDrafts?.includes(event.draft) || !reply?.streaming || reply.reviewTurn !== event.turn) return;
        this.patchStreaming(run, msg => ({ ...msg, meta: '正在校验插件…' }));
        void project.call('plugin_check', event.draft, { base: event.requestId }).catch(() => {});
        break;
      }
      case 'work_summary': {
        const last = chat.messages[id]?.at(-1);
        if (!last?.streaming || last.text.trim() || run.delta?.trim() || last.workSummary === event.summary) return;
        this.patchStreaming(run, msg => ({ ...msg, workSummary: event.summary || undefined }));
        break;
      }
      case 'stream_reset':
        run.delta = '';
        this.patchStreaming(run, msg => ({...msg, text:'', activities:undefined, drafts:undefined, workSummary:undefined}));
        break;
      case 'token': {
        run.delta = (run.delta ?? '') + event.delta;
        if (run.frame !== undefined) break;
        const flush = () => {
          run.frame = undefined;
          this.patchStreaming(run, msg => msg);
        };
        if (window.requestAnimationFrame) run.frame = window.requestAnimationFrame(flush);
        else flush();
        break;
      }

      case 'plan':
        this.patchStreaming(run, (msg) => ({ ...msg, plan: event.steps }));
        break;

      case 'coding_team':
        this.patchStreaming(run, msg => msg.codingTeamSeq !== undefined && (event.seq ?? 0) <= msg.codingTeamSeq
          ? msg : { ...msg, coding_team: event.coding_team, codingTeamSeq: event.seq });
        break;

      case 'artifact_start':
      case 'artifact_delta':
      case 'artifact_ready':
      case 'artifact_cancelled':
        this.patchStreaming(run, msg => ({ ...msg, drafts: updateDrafts(msg.drafts, event) }));
        break;

      case 'tool_update':
      case 'tool_call_started':
        if (event.tool.taskId && !this.state.loads.tasks.loading) this.refresh('tasks');
        this.patchStreaming(run, msg => {
          const previous = msg.tools ?? [];
          const tools = mergeTool(previous, event.tool);
          const phase = tools.length > previous.length && msg.text.trim();
          return {...msg, tools, workSummary:undefined, lastToolAt:Date.now(), drafts:settleDrafts(msg,event.tool),
            ...(phase && {text:'', phases:[...(msg.phases ?? []),{after:previous.length,text:msg.text}]})};
        });
        break;

      case 'tool_call_finished':
        this.patchStreaming(run, (msg) => ({
          ...msg,
          tools: (msg.tools ?? []).map((t) =>
            t.id === event.id
              ? {
                  ...t,
                  status: event.status,
                  duration: event.duration ?? t.duration,
                  summary: event.summary ?? t.summary,
                  body: event.body ?? t.body,
                }
              : t,
          ),
        }));
        break;

      case 'activity_start':
      case 'activity_update':
      case 'activity_end': {
        const activityId = event.type === 'activity_end' ? event.id : event.activity.id;
        const current = chat.messages[id].at(-1)?.activities ?? [];
        const existing = current.some(item => item.id === activityId);
        if (event.type === 'activity_start' ? existing || current.length >= 16 : !existing) return;
        const activities = current.filter(item => item.id !== activityId);
        if (event.type !== 'activity_end') activities.push(event.activity);
        this.patchStreaming(run, msg => ({ ...msg, activities: activities.length ? activities : undefined }));
        break;
      }
      case 'confirm_expired': {
        const last = chat.messages[id].at(-1);
        if (!last || !approvalsOf(last).some(entry => entry.requestId === event.requestId && !entry.resolution)) return;
        this.patchStreaming(run, msg => withApprovals(msg, approvalsOf(msg).map(entry =>
          entry.requestId === event.requestId ? { ...entry, resolution: event.approved === undefined ? 'expired' : event.approved ? 'allow' : 'deny' } : entry)));
        this.updateChat(agentId, { approvals: Math.max(0, chat.approvals - 1) });
        break;
      }
      case 'confirm_request': {
        if (!event.requestId || chat.messages[id].some(msg => approvalsOf(msg).some(entry => entry.requestId === event.requestId))) return;
        const { type, chatId, agentId: owner, ...approval } = event;
        this.patchStreaming(run, msg => withApprovals(msg, [...approvalsOf(msg), approval]));
        this.updateChat(agentId, { approvals: chat.approvals + 1 });
        if (agentId === this.state.agentId) {
          this.toast(`${event.title ?? event.tool} 需要授权`);
        }
        break;
      }
      case 'message_done': {
        this.finishProject(run);
        this.patchStreaming(run, (msg) => ({
          ...msg,
          text: event.content?.trim() ? event.content : msg.text,
          streaming: false,
          finishedAt: Date.now(),
          meta: event.meta ?? '已完成',
        }));
        const next = run.queue.shift()?.turn;
        if (next) {
          this.startTurn(run, next);
          break;
        }
        this.runs.delete(runKey(agentId, id));
        const pending = this.chat(agentId).messages[id].some(msg => msg.approval && !msg.approval.resolution);
        const viewing = this.state.agentId === agentId && this.state.activeId === id && this.state.view === 'chat' && !window.document?.hidden;
        this.updateChat(agentId, {
          sessions: chat.sessions.map(item => item.id === id ? {
            ...item, state: pending ? 'wait' : 'done', preview: pending ? '等你处理审批' : '已完成', time: '刚刚',
            notice: viewing || pending ? undefined : 'unread',
          } : item),
        });
        if (this.state.live && agentId === this.state.agentId && this.sessionTimer === null) {
          this.sessionTimer = window.setTimeout(() => {
            this.sessionTimer = null;
            if (!this.disposed && this.state.conn === 'ready' && this.state.agentId === agentId) void this.load('sessions');
          }, 600);
        }
        break;
      }
      case 'turn_stopped':
        this.finishStopped(run);
        break;
      case 'error':
        this.failRun(run, event.message);
        break;
      case 'session_bound':
        run.chatId = event.chatId;
        this.updateChat(agentId, {
          sessions: chat.sessions.map(item => item.id === id ? { ...item, chatId: event.chatId } : item),
        });
        break;
      case 'agent_stage':
        this.patchStreaming(run, msg => ({ ...msg, meta: `${event.stage} · ${event.percent}%` }));
        break;
    }
  }
}

export const store = new Store();

export function useApp(): AppState {
  return useSyncExternalStore(store.subscribe, store.getSnapshot, store.getSnapshot);
}
