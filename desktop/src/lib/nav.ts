import type { ViewId } from './types';
import type { IconName } from '../components/icons';
import { builtins, sidebarVisible, type PluginState } from '../plugins/registry';

export interface NavItem {
  id: ViewId;
  label: string;
  icon: IconName;
  group: '主' | '能力' | '系统' | '通知';
  kbd?: string;
}

/** 图标栏一级入口。低频能力不塞进一级，全部在这里有归属。 */
export const NAV: NavItem[] = [
  { id: 'chat', label: '会话', icon: 'i-chat', group: '主', kbd: '⌘1' },
  { id: 'tasks', label: '任务记录', icon: 'i-tasks', group: '通知', kbd: '⌘2' },
  ...builtins.map(({ view, name, icon }): NavItem => ({ id: view, label: name, icon, group: '能力' })),
  { id: 'skills', label: '技能与工具', icon: 'i-skill', group: '能力' },
  { id: 'memory', label: '记忆', icon: 'i-mem', group: '能力' },
  { id: 'knowledge', label: '知识库', icon: 'i-book', group: '能力' },
  { id: 'files', label: '文件与产出', icon: 'i-files', group: '能力' },
  { id: 'cron', label: '定时任务', icon: 'i-clock', group: '能力' },
  { id: 'plugins', label: '插件中心', icon: 'i-dash', group: '系统' },
  { id: 'about', label: '帮助与关于', icon: 'i-spark', group: '系统' },
  { id: 'settings', label: '设置', icon: 'i-settings', group: '系统', kbd: '⌘,' },
];

export function sidebarNav(state: PluginState): NavItem[] {
  return NAV.filter(item => {
    const plugin = builtins.find(entry => entry.view === item.id);
    return !plugin || sidebarVisible(plugin, state);
  });
}

/**
 * 非会话页的标题。副标题与左侧列表**不在这里** —— 它们要显示真实计数，
 * 统一由 `lib/view-meta.ts` 从 store 推导，避免这里再摆一串假数字。
 */
export const VIEW_TITLES: Record<ViewId, string> = {
  plugins: '插件中心',
  chat: '会话',
  tasks: '任务记录',
  evolution: '自进化',
  skills: '技能与工具',
  memory: '记忆',
  knowledge: '知识库',
  files: '文件与产出',
  cron: '定时任务',
  about: '帮助与关于',
  settings: '设置',
};
