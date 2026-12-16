/**
 * 左侧上下文列表与页面副标题的**唯一**数据来源。
 *
 * 早期版本这些是写死的（"5 个任务"、"18 个技能"、"1,284 条记忆"），连上真实网关后
 * 就变成假数字 —— 用户会以为自己的任务真的在跑。现在全部由 store 里的真实数据推导：
 * 有就显示真实计数，没有就显示 0 或省略，不再摆示例值。
 */
import type { IconName } from '../components/icons';
import type { AppState } from './store';
import type { ViewId } from './types';

export interface ContextRow {
  id: string;
  icon: IconName;
  name: string;
  meta: string;
  count?: number;
}

export interface ListModel {
  label: string;
  rows: ContextRow[];
  /** 当前选中的行 id；点击行会写回 filters[view] */
  active: string;
  /** false 表示这页的列表只是目录索引，点了不做筛选 */
  filters: boolean;
}

const plural = (n: number, unit: string) => `${n} ${unit}`;

export function listModel(view: ViewId, app: AppState): ListModel | null {
  const selected = app.filters[view];

  switch (view) {
    case 'tasks': {
      const counts = new Map<string, number>();
      for (const task of app.tasks) counts.set(task.state, (counts.get(task.state) ?? 0) + 1);
      const all = app.tasks.length;
      return {
        label: '任务状态',
        active: selected ?? 'all',
        filters: true,
        rows: [
          { id: 'all', icon: 'i-tasks', name: '全部任务', meta: plural(all, '个'), count: all },
          {
            id: 'run',
            icon: 'i-radio',
            name: '运行中',
            meta: plural(counts.get('run') ?? 0, '个'),
            count: counts.get('run') ?? 0,
          },
          {
            id: 'wait',
            icon: 'i-clock',
            name: '排队中',
            meta: plural(counts.get('wait') ?? 0, '个'),
            count: counts.get('wait') ?? 0,
          },
          {
            id: 'done',
            icon: 'i-check',
            name: '已完成',
            meta: plural(counts.get('done') ?? 0, '个'),
            count: counts.get('done') ?? 0,
          },
          {
            id: 'fail',
            icon: 'i-x',
            name: '失败',
            meta: plural(counts.get('fail') ?? 0, '个'),
            count: counts.get('fail') ?? 0,
          },
          { id: 'cancelled', icon: 'i-stop', name: '已取消', meta: plural(counts.get('cancelled') ?? 0, '个'), count: counts.get('cancelled') ?? 0 },
        ],
      };
    }

    case 'dashboard': {
      const agents = new Map<string, number>();
      for (const task of app.tasks) agents.set(task.agent, (agents.get(task.agent) ?? 0) + 1);
      const rows: ContextRow[] = [
        {
          id: 'all',
          icon: 'i-dash',
          name: '全部智能体',
          meta: plural(app.tasks.length, '个任务'),
          count: app.tasks.length,
        },
      ];
      for (const [agent, count] of agents) {
        rows.push({
          id: agent,
          icon: 'i-cell',
          name: agent,
          meta: plural(count, '个任务'),
          count,
        });
      }
      return { label: '智能体', rows, active: selected ?? 'all', filters: true };
    }

    case 'evolution': {
      const bucket = (predicate: (status: string) => boolean) =>
        app.proposals.filter((p) => predicate((p.status ?? '').toLowerCase())).length;
      const running = app.proposals.filter((p) => p.active).length;
      const completed = bucket((s) => s === 'completed');
      const failed = bucket((s) => s === 'failed' || s === 'rolledback');
      return {
        label: '提案状态',
        active: selected ?? 'all',
        filters: true,
        rows: [
          {
            id: 'all',
            icon: 'i-dna',
            name: '全部记录',
            meta: plural(app.proposals.length, '条'),
            count: app.proposals.length,
          },
          { id: 'active', icon: 'i-radio', name: '进行中', meta: plural(running, '条'), count: running },
          { id: 'completed', icon: 'i-check', name: '已完成', meta: plural(completed, '条'), count: completed },
          { id: 'failed', icon: 'i-x', name: '失败/回滚', meta: plural(failed, '条'), count: failed },
        ],
      };
    }

    case 'skills': {
      const counts = new Map<string, number>();
      for (const skill of app.skills) counts.set(skill.cat, (counts.get(skill.cat) ?? 0) + 1);
      const enabled = app.skills.filter((s) => s.status === 'on').length;
      return {
        label: '技能分类',
        active: selected ?? 'all',
        filters: true,
        rows: [
          {
            id: 'all',
            icon: 'i-skill',
            name: '全部技能',
            meta: `${plural(app.skills.length, '个')} · ${enabled} 个已启用`,
            count: app.skills.length,
          },
          { id: 'office', icon: 'i-doc', name: '办公', meta: plural(counts.get('office') ?? 0, '个'), count: counts.get('office') ?? 0 },
          { id: 'dev', icon: 'i-code', name: '开发', meta: plural(counts.get('dev') ?? 0, '个'), count: counts.get('dev') ?? 0 },
          {
            id: 'finance',
            icon: 'i-sheet',
            name: '金融',
            meta: plural(counts.get('finance') ?? 0, '个'),
            count: counts.get('finance') ?? 0,
          },
          {
            id: 'custom',
            icon: 'i-spark',
            name: '自定义',
            meta: plural(counts.get('custom') ?? 0, '个'),
            count: counts.get('custom') ?? 0,
          },
        ],
      };
    }

    case 'memory': {
      const rows: ContextRow[] = [
        {
          id: 'all',
          icon: 'i-mem',
          name: '全部记忆',
          meta: app.memoryStats ? plural(app.memoryStats.total_active, '条') : '—',
          count: app.memoryStats?.total_active,
        },
      ];
      for (const group of app.memory) {
        rows.push({
          id: group.id,
          icon: 'i-branch',
          name: group.title,
          meta: plural(group.rows.length, '条'),
          count: group.rows.length,
        });
      }
      return { label: '记忆范围', rows, active: selected ?? 'all', filters: true };
    }

    case 'files': {
      const rows: ContextRow[] = [
        {
          id: 'root',
          icon: 'i-folder',
          name: app.filePath === '.' ? '工作区' : '工作区根目录',
          meta: app.files.length ? plural(app.files.length, '项') : '当前目录',
        },
      ];
      const dirs = app.files.filter((f) => f.isDir);
      // 不再截断：目录索引本来就要能翻到底，列表可滚动、搜索框也能过滤。
      // 第二行显示修改时间而不是重复的「目录」——图标已经说明了它是目录。
      for (const dir of dirs) {
        rows.push({
          id: `dir-${dir.path}`,
          icon: 'i-folder',
          name: dir.name,
          meta: dir.time || '目录',
        });
      }
      return { label: '产出目录', rows, active: 'root', filters: false };
    }

    case 'cron': {
      const on = app.cron.filter((c) => c.on).length;
      const off = app.cron.length - on;
      return {
        label: '调度状态',
        active: selected ?? 'all',
        filters: true,
        rows: [
          { id: 'all', icon: 'i-clock', name: '全部任务', meta: plural(app.cron.length, '个'), count: app.cron.length },
          { id: 'on', icon: 'i-play', name: '已启用', meta: plural(on, '个'), count: on },
          { id: 'off', icon: 'i-stop', name: '已暂停', meta: plural(off, '个'), count: off },
        ],
      };
    }

    case 'about':
      return {
        label: '帮助主题',
        active: selected ?? 'runtime',
        filters: true,
        rows: [
          { id: 'runtime', icon: 'i-cpu', name: '运行信息', meta: '服务状态与诊断' },
          { id: 'start', icon: 'i-spark', name: '快速上手', meta: '接入模型与桌面偏好' },
          { id: 'shortcuts', icon: 'i-dash', name: '快捷键', meta: '应用内操作' },
        ],
      };

    case 'settings':
      return {
        label: '设置分组',
        active: selected ?? 'model',
        filters: true,
        rows: [
          { id: 'model', icon: 'i-cpu', name: '模型', meta: app.config ? '已读取 config' : '未连接' },
          { id: 'team', icon: 'i-spark', name: '智能体', meta: '协作角色 / 模型 / 并发' },
          { id: 'perm', icon: 'i-shield', name: '权限与沙箱', meta: '路径访问 / 代理' },
          { id: 'memory', icon: 'i-mem', name: '进化与记忆', meta: '自动改进开关' },
          { id: 'appearance', icon: 'i-sun', name: '外观', meta: '主题 / 密度 / 字号 / 回车发送' },
          { id: 'desktop', icon: 'i-tray', name: '系统集成', meta: '托盘 / 快捷键 / 登录项' },
          { id: 'channel', icon: 'i-bell', name: '通道', meta: '启停 / 凭据' },
          { id: 'persona', icon: 'i-dna', name: '人格文件', meta: 'AGENTS / SOUL / USER' },
          { id: 'advanced', icon: 'i-settings', name: '高级', meta: '网关 / 日志 / 原始配置' },
        ],
      };

    case 'chat':
      return null;
  }
}

/** 顶部副标题：全部来自真实计数，没有就写没有 */
export function viewSubtitle(view: ViewId, app: AppState): string {
  switch (view) {
    case 'chat':
      return '';
    case 'tasks': {
      const running = app.tasks.filter((t) => t.state === 'run').length;
      const waiting = app.tasks.filter((t) => t.state === 'wait').length;
      const failed = app.tasks.filter((t) => t.state === 'fail').length;
      if (app.tasks.length === 0) return app.live ? '还没有任务记录' : '演示数据';
      return [
        plural(app.tasks.length, '个任务'),
        running ? `${running} 个运行中` : '',
        waiting ? `${waiting} 个排队` : '',
        failed ? `${failed} 个失败` : '',
      ]
        .filter(Boolean)
        .join(' · ');
    }
    case 'dashboard':
      return app.stats
        ? `最近 7 天 · ${app.stats.tasks.completed} 次完成 · ${app.stats.tasks.failed} 次失败`
        : '最近 7 天 · 全部智能体';
    case 'evolution': {
      const active = app.proposals.filter((p) => p.active).length;
      const tools = app.toolEvolutions.length;
      // 只有工具进化没有技能进化时，别写「还没有进化记录」—— 下面明明列着东西
      if (app.proposals.length === 0 && tools === 0) return '还没有进化记录';
      return [
        app.proposals.length ? `${app.proposals.length} 条技能进化` : '',
        tools ? `${tools} 条工具进化` : '',
        active ? `${active} 条进行中` : '',
      ]
        .filter(Boolean)
        .join(' · ');
    }
    case 'skills': {
      if (app.skills.length === 0) return '还没有技能';
      const on = app.skills.filter((s) => s.status === 'on').length;
      const needConfig = app.skills.filter((s) => s.status === 'config').length;
      return [
        plural(app.skills.length, '个技能'),
        `${on} 个已启用`,
        needConfig ? `${needConfig} 个停用技能声明了依赖` : '',
      ]
        .filter(Boolean)
        .join(' · ');
    }
    case 'memory': {
      const stats = app.memoryStats;
      if (!stats) return app.live ? '正在读取记忆统计' : '三层记忆 · 演示数据';
      return `${stats.total_active} 条 · 长期 ${stats.long_term} · 短期 ${stats.short_term} · 回收站 ${stats.deleted_in_recycle_bin}`;
    }
    case 'files':
      return app.filePath === '.'
        ? '工作区根目录 · 单击预览，空格放大，↑ ↓ 切换'
        : `${app.filePath} · ${app.files.length} 项`;
    case 'cron': {
      if (app.cron.length === 0) return '还没有定时任务';
      const on = app.cron.filter((c) => c.on).length;
      return `${plural(app.cron.length, '个任务')} · ${on} 个已启用 · ${app.cron.length - on} 个已暂停`;
    }
    case 'about':
      return '查看连接状态、设置入口和常用快捷键';
    case 'settings':
      return app.config ? '外观偏好即时生效 · 模型配置保存后需重启网关' : '未连接网关时服务配置只读';
  }
}
