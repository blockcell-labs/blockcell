/**
 * 网关原始响应 → 视图行。
 *
 * 视图只认 `fixtures.ts` 里那几个行类型，演示数据和真实数据都映射到同一形状，
 * 所以页面里没有 `if (live)` 分支 —— 数据来源只有 store 知道。
 */
import type {
  CronJob,
  EvolutionRecord,
  EvolutionSummary,
  FileEntry,
  MemoryEntry,
  SessionEntry,
  SkillEntry,
  StatsResponse,
  TaskInfo,
} from './api';
import type {
  CronRow,
  FileRow,
  MemoryGroup,
  Proposal,
  SkillCard,
  TaskCard,
} from './fixtures';
import { formatBytes, percentFrom, relativeTime, truncate, untilTime } from './format';

const TASK_STATE: Record<TaskInfo['status'], { state: TaskCard['state']; label: string }> = {
  queued: { state: 'wait', label: '排队中' },
  running: { state: 'run', label: '运行中' },
  completed: { state: 'done', label: '已完成' },
  failed: { state: 'fail', label: '失败' },
  cancelled: { state: 'cancelled', label: '已取消' },
};

export function toTaskCard(task: TaskInfo): TaskCard {
  const mapped = TASK_STATE[task.status] ?? { state: 'fail' as const, label: task.status };
  const start = task.started_at ? Date.parse(task.started_at) : null;
  const end = task.completed_at ? Date.parse(task.completed_at) : null;
  const elapsed = start ? (end ?? Date.now()) - start : null;

  const percent = percentFrom(task.progress);
  const progress = task.status === 'completed' ? 100 : percent;

  const tail =
    task.status === 'completed'
      ? truncate(task.result ?? '已完成', 28)
      : task.status === 'failed' || task.status === 'cancelled'
        ? truncate(task.error ?? mapped.label, 28)
        : task.progress
          ? truncate(task.progress, 28)
          : mapped.label;

  return {
    id: task.id,
    title: task.label || truncate(task.task_description, 48),
    state: mapped.state,
    stateLabel: mapped.label,
    agent: task.agent_id ?? 'default',
    progress,
    tags: [task.origin_channel || 'ws', task.agent_type || 'general'],
    foot: [
      elapsed === null ? relativeTime(task.created_at) : formatElapsed(elapsed, task.status),
      tail,
    ],
    desc: task.task_description,
    sessionId: task.origin_chat_id || undefined,
    originChannel: task.origin_channel,
    originAccountId: task.origin_account_id ?? undefined,
    agentType: task.agent_type ?? undefined,
    result: task.result,
    error: task.error,
    terminal:
      task.status === 'completed' || task.status === 'failed' || task.status === 'cancelled',
  };
}

function formatElapsed(ms: number, status: TaskInfo['status']): string {
  if (ms < 1000) return status === 'running' ? '刚开始' : '不到 1 秒';
  const seconds = Math.floor(ms / 1000);
  if (seconds < 60) return status === 'running' ? `已运行 ${seconds} 秒` : `耗时 ${seconds} 秒`;
  const minutes = Math.floor(seconds / 60);
  const rest = seconds % 60;
  const text = `${minutes} 分 ${rest} 秒`;
  return status === 'running' ? `已运行 ${text}` : `耗时 ${text}`;
}

const CATEGORY_MAP: Array<[RegExp, SkillCard['cat']]> = [
  [/sheet|doc|office|mail|excel|word|pdf|表格|文档|邮件/i, 'office'],
  [/dev|code|shell|git|test|web|search|code/i, 'dev'],
  [/finance|quote|stock|crypto|trade|行情|金融/i, 'finance'],
];

function skillIcon(name: string): string {
  if (/sheet|excel|表格/i.test(name)) return 'i-sheet';
  if (/doc|pdf|文档/i.test(name)) return 'i-doc';
  if (/mail|邮件/i.test(name)) return 'i-mail';
  if (/web|search|search|搜索|抓取/i.test(name)) return 'i-globe';
  if (/code|review|代码/i.test(name)) return 'i-code';
  if (/shell|term|命令/i.test(name)) return 'i-term';
  if (/cron|定时/i.test(name)) return 'i-clock';
  if (/db|sql|数据库/i.test(name)) return 'i-db';
  return 'i-skill';
}

export function toSkillCard(skill: SkillEntry, enabled: boolean): SkillCard {
  const cat =
    CATEGORY_MAP.find(([pattern]) => pattern.test(`${skill.name} ${skill.category}`))?.[1] ??
    (skill.source === 'builtin' ? 'office' : 'custom');
  const requires = [
    ...(skill.meta?.requires?.env ?? []),
    ...(skill.meta?.requires?.bins ?? []),
  ];

  return {
    id: skill.name,
    rawName: skill.name,
    name: skill.name.replace(/[-_]/g, ' '),
    ver: `${skill.source === 'builtin' ? '内置' : '用户'} · ${skill.category || '未分类'}`,
    cat,
    desc: skill.description || '（无描述）',
    tags: skill.meta?.triggers ?? [],
    status: enabled ? 'on' : requires.length > 0 ? 'config' : 'off',
    icon: skillIcon(skill.name),
    source: skill.source,
    requires,
  };
}

const SCOPE_GROUPS: Array<{ scope: string; title: string; desc: string }> = [
  { scope: 'project', title: '项目事实', desc: '从代码与文档里抽的稳定事实，改动少但影响大' },
  { scope: 'preference', title: '用户偏好', desc: '交互偏好，优先级高于项目默认值' },
  { scope: 'long_term', title: '长期记忆', desc: '跨会话保留的结论与决策' },
  { scope: 'short_term', title: '会话记忆', desc: '按会话压缩，保留结论与决策，丢弃过程' },
];

export function toMemoryGroups(entries: MemoryEntry[]): MemoryGroup[] {
  const buckets = new Map<string, MemoryGroup['rows']>();

  for (const entry of entries) {
    const item = entry.item;
    const scope = item.scope || 'short_term';
    const list = buckets.get(scope) ?? [];
    list.push({
      id: item.id,
      title: item.title?.trim() || truncate(item.summary || item.content, 34),
      body: truncate(item.summary || item.content, 240),
      content: item.content,
      meta: [
        `来源：${item.source || item.channel || '未记录'}`,
        `重要度 ${item.importance.toFixed(2)}`,
        `命中 ${item.access_count} 次`,
        relativeTime(item.created_at),
      ],
      hit: entry.score?.toFixed(2),
    });
    buckets.set(scope, list);
  }

  const groups: MemoryGroup[] = [];
  for (const spec of SCOPE_GROUPS) {
    const rows = buckets.get(spec.scope);
    if (rows?.length) groups.push({ id: spec.scope, title: spec.title, desc: spec.desc, rows });
    buckets.delete(spec.scope);
  }
  for (const [scope, rows] of buckets) {
    groups.push({ id: scope, title: scope, desc: '其他作用域', rows });
  }
  return groups;
}

const FILE_TYPE: Record<string, FileRow['type']> = {
  doc: 'doc',
  docx: 'doc',
  md: 'doc',
  pdf: 'doc',
  txt: 'doc',
  xls: 'sheet',
  xlsx: 'sheet',
  csv: 'sheet',
  ts: 'code',
  tsx: 'code',
  js: 'code',
  py: 'code',
  rs: 'code',
  sh: 'code',
  json: 'code',
  yaml: 'code',
  yml: 'code',
  toml: 'code',
};

export function toFileRow(entry: FileEntry): FileRow {
  const ext = entry.name.includes('.') ? entry.name.split('.').pop()!.toLowerCase() : '';
  return {
    name: entry.name,
    type: entry.is_dir ? 'dir' : (FILE_TYPE[ext] ?? 'other'),
    // 目录没有大小，写 '—'：写「目录」会和左边的「类型」列重复
    size: entry.is_dir ? '—' : formatBytes(entry.size),
    source: entry.path,
    time: relativeTime(entry.modified),
    path: entry.path,
    isDir: entry.is_dir,
    bytes: entry.size,
  };
}

export function toCronRow(job: CronJob): CronRow {
  const schedule = job.schedule ?? ({} as CronJob['schedule']);
  const expr =
    schedule.kind === 'cron'
      ? (schedule.expr ?? '—')
      : schedule.kind === 'every'
        ? !schedule.everyMs ? '—' : schedule.everyMs % 60000 === 0
          ? `每 ${schedule.everyMs / 60000} 分钟` : `每 ${schedule.everyMs / 1000} 秒`
        : schedule.atMs
          ? new Date(schedule.atMs).toLocaleString('zh-CN', { hour12: false })
          : '—';

  const next = job.state?.nextRunAtMs ? untilTime(job.state.nextRunAtMs) : job.enabled ? '—' : '已暂停';
  const nextAbs = job.state?.nextRunAtMs
    ? new Date(job.state.nextRunAtMs).toLocaleString('zh-CN', {
        month: 'numeric',
        day: 'numeric',
        hour: '2-digit',
        minute: '2-digit',
        hour12: false,
      })
    : '—';
  const last = job.state?.lastRunAtMs
    ? `${relativeTime(job.state.lastRunAtMs)} ${job.state.lastStatus ?? ''}`.trim()
    : '还没跑过';

  return {
    id: job.id,
    name: job.name,
    desc: job.payload?.message ?? '（无描述）',
    expr,
    next: nextAbs,
    nextIn: next,
    last,
    on: job.enabled,
    kind: schedule.kind,
    payloadKind: job.payload?.kind,
    timezone: schedule.tz,
    message: job.payload?.message,
    nextAt: job.state?.nextRunAtMs ?? null,
    lastStatus: job.state?.lastStatus ?? null,
  };
}

const EVOLUTION_STATUS: Record<string, string> = {
  triggered: '已触发',
  generating: '生成补丁',
  generated: '已生成',
  auditing: '审计中',
  auditpassed: '审计通过',
  auditfailed: '审计未过',
  compilepassed: '编译通过',
  compilefailed: '编译失败',
  observing: '观察中',
  completed: '已完成',
  rolledback: '已回滚',
  failed: '失败',
  dryrunpassed: '试运行通过',
  dryrunfailed: '试运行失败',
  testing: '测试中',
  testpassed: '测试通过',
  testfailed: '测试失败',
  rollingout: '灰度中',
};

export function evolutionStatusLabel(status: string): string {
  return EVOLUTION_STATUS[status.toLowerCase()] ?? status;
}

const TRIGGER_LABEL: Record<string, string> = {
  ManualRequest: '手动触发',
  FailureThreshold: '失败次数达阈值',
  Feedback: '用户反馈',
  Scheduled: '定时触发',
};

/**
 * `{ ManualRequest: { description } }` → 「手动触发：验证链路」。
 * 直接 `${trigger}` 会渲染成 [object Object]；塞进 React 子节点更会直接抛错。
 */
export function triggerText(trigger: unknown): string {
  if (!trigger) return '';
  if (typeof trigger === 'string') return trigger;
  if (typeof trigger !== 'object') return String(trigger);
  const entry = Object.entries(trigger as Record<string, unknown>)[0];
  if (!entry) return '';
  const [kind, payload] = entry;
  const label = TRIGGER_LABEL[kind] ?? kind;
  let detail = '';
  if (typeof payload === 'string') detail = payload;
  else if (payload && typeof payload === 'object') {
    const obj = payload as Record<string, unknown>;
    const raw = obj.description ?? obj.reason ?? obj.message ?? '';
    detail = typeof raw === 'string' ? raw : '';
  }
  return detail ? `${label}：${truncate(detail, 60)}` : label;
}

export function toProposal(record: EvolutionRecord): Proposal {
  const active = ['triggered', 'generating', 'auditing', 'observing', 'testing', 'rollingout'].includes(
    record.status.toLowerCase(),
  );
  const audit = record.audit?.passed;
  const trigger = triggerText(record.context?.trigger);
  return {
    id: record.id,
    title: `${record.skill_name} · ${evolutionStatusLabel(record.status)}`,
    desc:
      truncate(record.patch?.summary ?? record.context?.reason ?? record.audit?.summary ?? '（无摘要）', 200),
    add: audit === true ? '通过' : audit === false ? '未过' : '',
    del: `第 ${record.attempt} 次`,
    meta: `${relativeTime(record.created_at)}${trigger ? ` · ${trigger}` : ''}`,
    status: record.status,
    statusLabel: evolutionStatusLabel(record.status),
    active,
    skillName: record.skill_name,
    diff: record.patch?.diff ?? null,
    reason: record.context?.reason ?? (trigger || null),
  };
}

export interface DashboardModel {
  cards: { label: string; value: string; unit: string; delta: string; up: boolean }[];
  chart: { day: string; v: number }[];
  recent: {
    state: 'run' | 'wait' | 'ok' | 'fail';
    title: string;
    meta: string;
    time: string;
    agent: string;
  }[];
}

export function toDashboard(
  stats: StatsResponse,
  tasks: TaskInfo[],
  sessions: SessionEntry[],
  summary: EvolutionSummary | null,
): DashboardModel {
  const total = stats.tasks.queued + stats.tasks.running + stats.tasks.completed + stats.tasks.failed;
  const done = stats.tasks.completed;
  const successRate = total === 0 ? 0 : (done / total) * 100;

  const cards = [
    {
      label: '任务总数',
      value: String(total),
      unit: '个',
      delta: `${stats.tasks.running} 运行 · ${stats.tasks.queued} 排队`,
      up: stats.tasks.running > 0,
    },
    {
      label: '成功率',
      value: total === 0 ? '—' : successRate.toFixed(1),
      unit: total === 0 ? '' : '%',
      delta: total === 0 ? '还没有完成记录' : `${done}/${total}`,
      up: successRate >= 80,
    },
    {
      label: '记忆条目',
      value: String(stats.memory_items),
      unit: '条',
      delta: `工具 ${stats.tools_count} 个`,
      up: true,
    },
    {
      label: '技能进化',
      value: String((summary?.skill_evolution.total ?? 0) + (summary?.tool_evolution.total ?? 0)),
      unit: '条',
      delta: `${(summary?.skill_evolution.active ?? 0) + (summary?.tool_evolution.active ?? 0)} 条进行中`,
      up: (summary?.skill_evolution.active ?? 0) > 0,
    },
  ];

  // 图表用会话的 updated_at 按天分桶，统计**当天活跃的会话数**。
  // 不用 message_count 求和：一个会话今天被更新时会把历史消息全算进今天，
  // 出现"今天 1292 条"这种假高峰。真数据，不编曲线。
  const days = 7;
  const buckets = new Map<string, number>();
  for (let i = days - 1; i >= 0; i -= 1) {
    const d = new Date();
    d.setDate(d.getDate() - i);
    buckets.set(`${d.getMonth() + 1}-${String(d.getDate()).padStart(2, '0')}`, 0);
  }
  for (const session of sessions) {
    const date = new Date(session.updated_at);
    if (Number.isNaN(date.getTime())) continue;
    const key = `${date.getMonth() + 1}-${String(date.getDate()).padStart(2, '0')}`;
    if (buckets.has(key)) buckets.set(key, (buckets.get(key) ?? 0) + 1);
  }
  const chart = [...buckets].map(([day, v]) => ({ day, v }));

  const recent = tasks.filter(task => task.status !== 'cancelled').slice(0, 5).map((task) => {
    const mapped = TASK_STATE[task.status] ?? { state: 'fail' as const, label: task.status };
    return {
      state:
        mapped.state === 'done' ? ('ok' as const) : (mapped.state as 'run' | 'wait' | 'fail'),
      title: task.label || truncate(task.task_description, 40),
      meta: `${task.agent_id ?? 'default'} · ${task.agent_type ?? 'general'}`,
      time:
        task.status === 'running'
          ? '进行中'
          : task.completed_at
            ? relativeTime(task.completed_at)
            : relativeTime(task.created_at),
      agent: task.agent_id ?? 'default',
    };
  });

  return { cards, chart, recent };
}
