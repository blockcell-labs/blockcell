/**
 * 演示数据。真实运行时这些来自网关的 /v1/sessions、/v1/skills、/v1/cron 等接口；
 * 结构与接口字段一一对应，替换数据源时视图层不用改。
 */

import type { ContextRef } from './types';

export interface TaskCard {
  unread?: boolean;
  collaboration?: import('./collaboration').Collaboration;
  created?: number;
  completed?: number;
  id: string;
  title: string;
  state: 'run' | 'wait' | 'done' | 'fail' | 'cancelled';
  stateLabel: string;
  agent: string;
  progress: number | null;
  stage?: string;
  totalTokens?: number;
  totalTools?: number;
  tags: string[];
  foot: [string, string];
  /* --- 接真实网关后补的字段（演示数据里可缺） --- */
  desc?: string;
  /** 任务来源会话，用于「查看会话」 */
  sessionId?: string;
  originChannel?: string;
  originAccountId?: string;
  agentType?: string;
  result?: string | null;
  error?: string | null;
  /** 终态任务才能删 */
  terminal?: boolean;
}

export const TASKS: TaskCard[] = [
  {
    id: 't-1',
    title: '合并三份订单 CSV，去重后出 Q4 汇总',
    state: 'wait',
    stateLabel: '等待审批',
    agent: 'default',
    progress: 45,
    tags: ['写 outputs/', 'shell_run'],
    foot: ['2 分钟前暂停', '等你确认'],
  },
  {
    id: 't-2',
    title: '监控 TSLA 跌破 200 并推送提醒',
    state: 'run',
    stateLabel: '运行中',
    agent: 'default',
    progress: 72,
    tags: ['只读', 'cron'],
    foot: ['已运行 2 分 14 秒', '下次检查 09:35'],
  },
  {
    id: 't-3',
    title: '整理 Q4 财务报表，生成对比 PDF',
    state: 'run',
    stateLabel: '运行中',
    agent: 'ops',
    progress: 30,
    tags: ['读本地', '写 outputs/'],
    foot: ['已运行 48 秒', '预计还需 1 分钟'],
  },
  {
    id: 't-4',
    title: '审查 flaky 测试并给出最小补丁',
    state: 'done',
    stateLabel: '已完成',
    agent: 'research',
    progress: 100,
    tags: ['只读', 'code'],
    foot: ['今天 09:12', '1 个产出'],
  },
  {
    id: 't-5',
    title: '发送盘前摘要到团队邮件组',
    state: 'fail',
    stateLabel: '失败',
    agent: 'default',
    progress: 60,
    tags: ['SMTP', '需要授权码'],
    foot: ['今天 08:58', '授权码错误'],
  },
];

export interface SkillCard {
  id: string;
  name: string;
  ver: string;
  cat: 'office' | 'dev' | 'finance' | 'custom';
  desc: string;
  tags: string[];
  status: 'on' | 'update' | 'config' | 'off';
  icon: string;
  /* --- 真实数据补充 --- */
  /** 技能真实名（可含 -/_），删除与启停用它 */
  rawName?: string;
  source?: string;
  /** 缺依赖时的提示（requires.env / bins） */
  requires?: string[];
}

export const SKILLS: SkillCard[] = [
  {
    id: 'sk-sheet',
    name: '表格处理',
    ver: 'v2.1.0 · office',
    cat: 'office',
    desc: '读写 xlsx / csv，做透视、去重、批量改名；大文件走流式，不整表读进内存。',
    tags: ['read', 'write', 'xlsx'],
    status: 'on',
    icon: 'i-sheet',
  },
  {
    id: 'sk-doc',
    name: '文档解析',
    ver: 'v1.8.3 · office',
    cat: 'office',
    desc: 'PDF / Word / Markdown 抽取正文与表格，保留页码，便于引用出处。',
    tags: ['read', 'pdf', 'docx'],
    status: 'on',
    icon: 'i-doc',
  },
  {
    id: 'sk-mail',
    name: '邮件收发',
    ver: 'v1.0.9 · office',
    cat: 'office',
    desc: 'IMAP 读取与 SMTP 发送；首次使用需填写授权码，凭据存本地钥匙串。',
    tags: ['imap', 'smtp'],
    status: 'config',
    icon: 'i-mail',
  },
  {
    id: 'sk-web',
    name: '网页抓取',
    ver: 'v3.0.2 · dev',
    cat: 'dev',
    desc: '带 SSRF 校验的抓取与抽取，自动跟随重定向，结果按可信度排序。',
    tags: ['http', 'extract'],
    status: 'update',
    icon: 'i-globe',
  },
  {
    id: 'sk-code',
    name: '代码审查',
    ver: 'v1.4.0 · dev',
    cat: 'dev',
    desc: '读 diff、跑 lint、给出最小补丁；写文件前必须经审批链。',
    tags: ['read', 'patch'],
    status: 'on',
    icon: 'i-code',
  },
  {
    id: 'sk-shell',
    name: '命令执行',
    ver: 'v2.3.1 · dev',
    cat: 'dev',
    desc: '在沙箱内跑 shell；危险命令由 runtime 的 DangerousOperation 阶段拦截。',
    tags: ['shell', 'sandbox'],
    status: 'on',
    icon: 'i-term',
  },
  {
    id: 'sk-quote',
    name: '行情查询',
    ver: 'v1.2.5 · finance',
    cat: 'finance',
    desc: 'A 股 / 美股 / 港股报价与公告，支持阈值监控；涨跌配色按国内习惯。',
    tags: ['quote', 'cron'],
    status: 'on',
    icon: 'i-sheet',
  },
  {
    id: 'sk-cron',
    name: '定时调度',
    ver: 'v1.6.0 · finance',
    cat: 'finance',
    desc: 'cron 表达式与自然语言互转，失败自动暂停并通知，不会静默重试。',
    tags: ['cron', 'notify'],
    status: 'on',
    icon: 'i-clock',
  },
  {
    id: 'sk-db',
    name: '数据库查询',
    ver: 'v1.1.0 · custom',
    cat: 'custom',
    desc: '只读连接 Postgres / MySQL，SQL 需通过白名单校验，禁止 DDL。',
    tags: ['sql', 'readonly'],
    status: 'off',
    icon: 'i-db',
  },
];

export interface MemoryGroup {
  id: string;
  title: string;
  desc: string;
  rows: { id: string; title: string; body: string; content?: string; meta: string[]; hit?: string }[];
}

export const MEMORY: MemoryGroup[] = [
  {
    id: 'project',
    title: '项目事实',
    desc: '从代码与文档里抽的稳定事实，改动少但影响大',
    rows: [
      {
        id: 'm1',
        title: '仓库只在 main 分支上工作',
        body: '约定：不创建新分支，所有改动直接进 main；提交前跑本地门禁 make test。',
        meta: ['来源：AGENTS.md', '置信度 0.98', '命中 12 次'],
        hit: '0.94',
      },
      {
        id: 'm2',
        title: '工具链固定 1.96.0',
        body: 'rust-toolchain.toml / Cargo.toml rust-version / release.yml / Dockerfile 四处必须一起改，改漏一处构建就漂。',
        meta: ['来源：Cargo.toml', '置信度 0.96', '命中 8 次'],
        hit: '0.91',
      },
      {
        id: 'm3',
        title: 'webui 有 dist 哈希断言',
        body: 'bin/blockcell/build.rs 会校验 webui/dist/source-hashes.txt 与 webui/src 全量文件，改了前端必须先 npm run build。',
        meta: ['来源：build.rs:101', '置信度 0.93', '命中 5 次'],
      },
    ],
  },
  {
    id: 'user',
    title: '用户偏好',
    desc: '交互偏好，优先级高于项目默认值',
    rows: [
      {
        id: 'm4',
        title: '结论先行，再给依据',
        body: '回答先给判断，再展开理由；不接受「让我先解释一下背景」这种开场。',
        meta: ['来源：会话 2026-11-30', '置信度 0.9', '命中 31 次'],
        hit: '0.88',
      },
      {
        id: 'm5',
        title: '股票涨跌用国内配色',
        body: '涨=红、跌=绿；货币默认 ¥。做金融界面时不要用欧美配色。',
        meta: ['来源：会话 2026-12-02', '置信度 0.95', '命中 4 次'],
      },
    ],
  },
  {
    id: 'session',
    title: '会话记忆',
    desc: '按会话压缩，保留结论与决策，丢弃过程',
    rows: [
      {
        id: 'm6',
        title: '桌面端与 WebUI 两端独立',
        body: '结论：不复用页面、不加载 webui/dist，只共享网关协议；代码里出现 platform === "desktop" 视为边界被破坏。',
        meta: ['压缩自 3 轮对话', '2026-12-11', '原文 4.2K → 180 字'],
        hit: '0.97',
      },
      {
        id: 'm7',
        title: '原型已按 P0 清单改完',
        body: '输入框 / 空状态场景卡 / 工具卡人话摘要 / 检查器按需 / 失败恢复 / 全文搜索 / 设置收敛，全部已实现并截图验收。',
        meta: ['压缩自 6 轮对话', '2026-12-11', '原文 11K → 210 字'],
      },
    ],
  },
];

export interface FileRow {
  name: string;
  type: 'doc' | 'sheet' | 'code' | 'dir' | 'image' | 'media' | 'archive' | 'other';
  size: string;
  source: string;
  time: string;
  /* --- 真实数据补充 --- */
  path?: string;
  isDir?: boolean;
  bytes?: number;
}

export const FILES: FileRow[] = [
  { name: 'Q4-财务报表.xlsx', type: 'sheet', size: '8.4 MB', source: '整理 Q4 财务报表', time: '今天 09:20' },
  { name: 'Q4-财务报表.pdf', type: 'doc', size: '2.1 MB', source: '整理 Q4 财务报表', time: '今天 09:21' },
  { name: '订单合并-2026Q4.xlsx', type: 'sheet', size: '3.1 MB', source: '合并三份订单 CSV', time: '今天 09:18' },
  { name: 'price_watch.py', type: 'code', size: '4.2 KB', source: '监控 TSLA 跌破 200', time: '今天 09:02' },
  { name: '竞品定价对比.xlsx', type: 'sheet', size: '10.3 MB', source: '竞品定价对比报告', time: '昨天 18:40' },
  { name: '入围简历-4份.zip', type: 'doc', size: '6.8 MB', source: '筛选入围简历', time: '昨天 16:12' },
  { name: 'flaky-test-补丁.diff', type: 'code', size: '2.1 KB', source: '审查 flaky 测试', time: '昨天 11:05' },
  { name: '每日盘前摘要-12-11.md', type: 'doc', size: '6.4 KB', source: '定时任务：盘前摘要', time: '今天 08:55' },
];

export interface CronRow {
  id: string;
  name: string;
  desc: string;
  expr: string;
  next: string;
  nextIn: string;
  last: string;
  on: boolean;
  /* --- 真实数据补充 --- */
  kind?: 'cron' | 'every' | 'at';
  payloadKind?: string;
  timezone?: string;
  message?: string;
  /** 下次触发的绝对时间戳（毫秒），「接下来 24 小时」按它排序 */
  nextAt?: number | null;
  /** 上次触发状态，如 success / failed */
  lastStatus?: string | null;
}

export const CRON: CronRow[] = [
  {
    id: 'c1',
    name: '工作日盘前摘要',
    desc: '每天 08:45 汇总持仓与隔夜要闻，写 outputs/ 并推送',
    expr: '45 8 * * 1-5',
    next: '明天 08:45',
    nextIn: '16 小时后',
    last: '今天 08:45 成功',
    on: true,
  },
  {
    id: 'c2',
    name: 'TSLA 价格监控',
    desc: '工作日盘中每 5 分钟检查，跌破 200 推送系统通知',
    expr: '*/5 9-16 * * 1-5',
    next: '今天 09:35',
    nextIn: '2 分钟后',
    last: '今天 09:30 未触发',
    on: true,
  },
  {
    id: 'c3',
    name: '周报汇总',
    desc: '每周五 17:30 汇总本周会话与产出，生成 markdown',
    expr: '30 17 * * 5',
    next: '周五 17:30',
    nextIn: '2 天后',
    last: '上周五 17:30 成功',
    on: true,
  },
  {
    id: 'c4',
    name: '盘后邮件推送',
    desc: '每天 16:05 发送当日摘要；因 SMTP 授权码失效已自动暂停',
    expr: '5 16 * * 1-5',
    next: '已暂停',
    nextIn: '需重新授权',
    last: '今天 16:05 失败',
    on: false,
  },
];

export const UPCOMING = [
  { t: '09:35', n: 'TSLA 价格监控', tag: '2 分钟后' },
  { t: '10:00', n: 'TSLA 价格监控', tag: '27 分钟后' },
  { t: '16:05', n: '盘后邮件推送（已暂停）', tag: '已跳过' },
  { t: '08:45', n: '工作日盘前摘要', tag: '明天' },
  { t: '17:30', n: '周报汇总', tag: '周五' },
];

export const DASHBOARD_STATS = [
  { label: '本周运行', value: '2,250', unit: '次', delta: '+12.4%', up: true },
  { label: '成功率', value: '96.2', unit: '%', delta: '+1.8pt', up: true },
  { label: '平均时长', value: '8.4', unit: 's', delta: '-0.6s', up: true },
  { label: '等待审批', value: '1', unit: '个', delta: '已停留 2 分钟', up: false },
];

export const DASHBOARD_CHART = [
  { day: '周四', v: 46 },
  { day: '周五', v: 62 },
  { day: '周六', v: 18 },
  { day: '周日', v: 12 },
  { day: '周一', v: 74 },
  { day: '周二', v: 88 },
  { day: '今天', v: 57 },
];

export const RECENT_RUNS = [
  { state: 'run', title: '监控 TSLA 跌破 200 并推送提醒', meta: 'default · 2 个工具', time: '进行中' },
  { state: 'wait', title: '合并三份订单 CSV，去重后出 Q4 汇总', meta: 'default · 等待 shell_run 授权', time: '2 分钟前' },
  { state: 'ok', title: '审查 flaky 测试并给出最小补丁', meta: 'research · 3 个工具', time: '09:12' },
  { state: 'fail', title: '发送盘前摘要到团队邮件组', meta: 'default · SMTP 535', time: '08:58' },
  { state: 'ok', title: '整理 Q4 财务报表，生成对比 PDF', meta: 'ops · 4 个工具', time: '08:40' },
];

export interface Proposal {
  id: string;
  title: string;
  desc: string;
  add: string;
  del: string;
  meta: string;
  /* --- 真实数据补充 --- */
  status?: string;
  statusLabel?: string;
  active?: boolean;
  skillName?: string;
  /** 补丁 diff 原文，详情里按等宽字体展示 */
  diff?: string | null;
  /** 触发原因 */
  reason?: string | null;
}

export const PROPOSALS: Proposal[] = [
  {
    id: 'p1',
    title: '工具失败后先做一次只读探测，再决定是否重试',
    desc: '观察到 3 次 SMTP 失败后立即重试，全部无效。提案改为先读配置确认凭据存在，缺失时直接给出配置入口。',
    add: '+38',
    del: '-12',
    meta: '来自 2026-12-08 ~ 12-10 的 14 次失败运行',
  },
  {
    id: 'p2',
    title: '审批卡补「影响范围 + 能否回滚」',
    desc: '用户拒绝写入的 2 次都发生在看不到影响范围时。提案在 confirm_request 里带上 scope 与 reversible 字段。',
    add: '+21',
    del: '-3',
    meta: '来自 2 次拒绝与 5 次追问',
  },
  {
    id: 'p3',
    title: '长任务把中间结论写进检查器，而不是刷屏',
    desc: '超过 60 秒的任务里，正文消息被中间状态占满。提案把过程移入右侧时间线，正文只留结论。',
    add: '+64',
    del: '-28',
    meta: '来自 4 个超过 2 分钟的任务',
  },
];

/** 空会话的场景卡：点一下就能跑，避免白板。 */
export const SCENARIOS = [
  { id: 's1', icon: 'i-folder', title: '读本地文件', desc: '把 ~/Downloads 里的 CSV 合并去重' },
  { id: 's2', icon: 'i-sheet', title: '查行情', desc: '监控 TSLA，跌破 200 提醒我' },
  { id: 's3', icon: 'i-doc', title: '整理表格', desc: '整理 Q4 财务报表，出对比 PDF' },
  { id: 's4', icon: 'i-clock', title: '定时任务', desc: '每天 8:45 生成盘前摘要' },
] as const;

export const RECENT_FILES = ['订单合并-2026Q4.xlsx', 'Q4-财务报表.xlsx', '每日盘前摘要-12-11.md'];

export interface SlashCommand {
  cmd: string;
  icon: string;
  name: string;
  desc: string;
  insert: string;
  /**
   * 少数命令是真的动作，不是往正文里插模板。
   * 之前 `/clear` 的 insert 是空串 —— 选中后什么都不发生，等于假按钮。
   */
  action?: 'clear';
}

export const SLASH_COMMANDS: SlashCommand[] = [
  { cmd: '/monitor', icon: 'i-radio', name: '/monitor', desc: '建一个价格/状态监控', insert: '监控 ' },
  { cmd: '/report', icon: 'i-doc', name: '/report', desc: '生成结构化报告', insert: '生成一份报告：' },
  { cmd: '/summarize', icon: 'i-mem', name: '/summarize', desc: '总结当前会话', insert: '总结一下当前会话的结论' },
  { cmd: '/cron', icon: 'i-clock', name: '/cron', desc: '新建定时任务', insert: '每天 8:45 ' },
  { cmd: '/plan', icon: 'i-branch', name: '/plan', desc: '只出计划不执行', insert: '先给计划，不要执行：' },
  { cmd: '/clear', icon: 'i-x', name: '/clear', desc: '开一个新会话（当前会话留在列表里）', insert: '', action: 'clear' },
];

export interface MentionItem extends ContextRef {
  desc: string;
}

export const MENTIONS: MentionItem[] = [
  { id: 'f1', kind: 'file', icon: 'i-sheet', name: '订单合并-2026Q4.xlsx', desc: '表格 · 3.1 MB' },
  { id: 'f2', kind: 'file', icon: 'i-doc', name: 'Q4-财务报表.pdf', desc: '文档 · 2.1 MB' },
  { id: 'f3', kind: 'folder', icon: 'i-folder', name: '~/work/blockcell/outputs', desc: '目录 · 14 个产出' },
  { id: 's1', kind: 'skill', icon: 'i-skill', name: '表格处理', desc: '技能 · v2.1.0' },
  { id: 'a1', kind: 'agent', icon: 'i-cell', name: 'research', desc: '智能体 · 只读' },
];
