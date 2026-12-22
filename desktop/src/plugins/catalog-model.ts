import type { PluginManifest } from '../../plugin-sdk';
import type { InstalledPackage, MarketEntry, OnlineMarket, PackageAction } from './packages';

export const sectionTitles = { market: '插件市场', all: '已安装', updates: '可更新', retained: '插件数据管理' };

export function pluginSection(filter?: string): keyof typeof sectionTitles {
  if (!filter || filter === 'market') return 'market';
  return filter === 'updates' || filter === 'retained' ? filter : 'all';
}

export const sourceLabels = {
  official: '官方签名有效', bundled: '随附样例', project: '本地项目',
  zip: '本地 ZIP · 未签名', unknown: '来源未确认',
};

export function sdkPermission(name: string): string {
  if (name === 'mcp.call:locknote:search_notes') return '只读搜索本机 Locknote 笔记。';
  if (name.startsWith('http.request:')) return `访问网站 ${name.slice(13)}，可向该域名发送数据。`;
  if (name.startsWith('mcp.call:') && name !== 'mcp.call:locknote:search_notes') return `调用只读工具 ${name.slice(9).replace(':', ' / ')}。`;
  const labels: Record<string, string> = {
    'fs.private': '读写插件私有文件。', 'db.sqlite': '使用独立 SQLite 数据库。',
    'llm.chat': '将输入发送到当前智能体的模型，可能产生费用。',
    'dialog.file': '通过系统选择框读取或导出文本文件。', 'dialog.confirm': '显示确认对话框。',
    'clipboard.read': '粘贴时读取剪贴板，其他读取需单次确认。', 'clipboard.write': '点击复制时写入剪贴板。',
  };
  return labels[name] ?? '';
}

export function permissionGroups(capabilities: readonly string[]) {
  const grouped = new Map<string, string[]>();
  for (const name of capabilities) {
    const group = name.startsWith('http.request:') ? 'network' : name.startsWith('mcp.call:') ? name.slice(0,name.lastIndexOf(':')) : name === 'llm.chat' ? 'model' : '';
    if (!group) continue;
    if (!grouped.has(group)) grouped.set(group, []);
    grouped.get(group)!.push(name);
  }
  return Array.from(grouped, ([group, keys]) => {
    if (group === 'network') return {keys, title:`网络访问 · ${keys.length} 个网站`, detail:keys.map(key => key.slice(13)).join('、')};
    if (group === 'model') return {keys, title:'AI 模型', detail:sdkPermission('llm.chat')};
    if (group === 'mcp.call:locknote') return {keys, title:'Locknote · 只读', detail:'搜索本机笔记，不允许修改或删除。'};
    return {keys, title:`${group.slice(9)} · 只读`, detail:keys.map(key => key.split(':')[2]).join('、')};
  });
}

export function localAccess(capabilities: readonly string[], temporary = false) {
  const notes = capabilities.filter(name => name.startsWith('clipboard.') || name === 'dialog.file').map(sdkPermission);
  if (!temporary && capabilities.some(name => ['storage.private','fs.private','db.sqlite'].includes(name))) notes.unshift('可在独立空间保存本地数据，每个工作区最多 5 MiB，不随 ZIP 导出。');
  if (!notes.length && !permissionGroups(capabilities).length) notes.push('仅显示工作区视图，不能联网或访问文件。');
  return notes;
}

export function enableSummary({ manifest, source, digest, adapted }: InstalledPackage) {
  const { id, name, version, capabilities } = manifest;
  const access = [...localAccess(capabilities), ...permissionGroups(capabilities).map(group => `${group.title}：${group.detail}`)];
  const local = source === 'project';
  return { id, name, version, digest, access, capabilities, author: manifest.author, icon: manifest.icon,
    iconColor: manifest.iconColor, iconPath: manifest.iconPath, local, adapted: local && !!adapted,
    source: local && adapted ? '本地改编' : sourceLabels[source], unsigned: source !== 'official' && source !== 'bundled' };
}

export interface PluginUpdate {
  action: Extract<PackageAction, { kind: 'installMarket' | 'installSample' | 'previewSample' }>;
  changes?: string;
}

export function availableUpdates(installed: InstalledPackage[], samples: MarketEntry[], online: OnlineMarket | null, now = Date.now()) {
  const local = new Map(installed.map(item => [item.manifest.id, item]));
  const updates = new Map<string, PluginUpdate>();
  const accepts = ({ manifest, status }: MarketEntry, source: InstalledPackage['source']) => {
    const item = local.get(manifest.id);
    return status === 'update' && item?.source === source && item.manifest.author === manifest.author;
  };
  for (const entry of samples) {
    if (!accepts(entry, 'bundled')) continue;
    const { id, version } = entry.manifest;
    updates.set(id, { action: { kind: 'installSample', id, version } });
  }
  if (online?.sequence && !online.error && !online.expired && online.expiresAt * 1000 > now) {
    for (const entry of online.entries) {
      if (!accepts(entry, 'official')) continue;
      const { id, version } = entry.manifest;
      updates.set(id, { action: { kind: 'installMarket', id, version, sequence: online.sequence }, changes: entry.changes });
    }
  }
  return updates;
}

export function packageStatus(item: InstalledPackage, paused: boolean) {
  if (!item.runnable) return { label: '仅管理', attention: true, tone: 'error' };
  if (item.failures >= 3 || item.exits >= 3) return { label: '自动停用', attention: true, tone: 'error' };
  if (!item.enabled) return { label: '已停用', attention: false, tone: 'muted' };
  const latest = item.events?.[0]?.kind;
  const attention = item.failures > 0 || (!!latest && !['ready', 'enabled', 'disabled', 'searchUnavailable'].includes(latest));
  if (paused) return { label: '已暂停', attention, tone: 'muted' };
  return attention ? { label: '需处理', attention, tone: 'warning' } : { label: '已启用', attention, tone: 'active' };
}

export function matchesInstalled(item: InstalledPackage, filter: string | undefined, paused: boolean, update: boolean) {
  switch (filter) {
    case 'builtin': return false;
    case 'official': case 'bundled': return item.source === filter;
    case 'personal': return item.source !== 'official' && item.source !== 'bundled';
    case 'attention': return packageStatus(item, paused).attention;
    case 'updates': return update;
    case 'enabled': return item.runnable && item.enabled && !paused;
    case 'disabled': return item.runnable && !item.enabled;
    default: return true;
  }
}

export function matchesTerms(query: string, ...fields: string[]) {
  const text = fields.join(' ').toLowerCase();
  return query.toLowerCase().trim().split(/\s+/).every(term => text.includes(term));
}

export function matchesManifest(query: string, manifest: PluginManifest, source: InstalledPackage['source'], ...extra: string[]) {
  const labels: Record<string, string> = {
    'storage.private': '私有存储', 'ui.workspace': '工作区视图', 'mcp.call:locknote:search_notes': 'MCP 笔记搜索',
  };
  const permissions = manifest.capabilities.map(name => labels[name] ?? sdkPermission(name));
  return matchesTerms(query, manifest.name, manifest.id, manifest.author, manifest.description, `v${manifest.version}`,
    sourceLabels[source], ...manifest.capabilities, ...permissions, ...extra);
}
