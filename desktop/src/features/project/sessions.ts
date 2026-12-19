import type { SessionSummary } from '../../lib/types';
import type { RecentProject } from './navigator';

const backgroundChannels = new Set(['ghost', 'cron', 'heartbeat', 'system']);

export function projectMatches(item: RecentProject, query: string) {
  return [item.name, item.alias].some(value => value?.toLowerCase().includes(query));
}

export function sidebarSessions(rows: SessionSummary[], projects: RecentProject[],
  owner: (row: SessionSummary) => string | null | undefined, query: string,
  inHistory: (row: SessionSummary, term: string) => boolean) {
  const term = query.trim().toLowerCase();
  const byId = new Map(projects.map(item => [item.id, item]));
  const groups = new Map<string, SessionSummary[]>();
  const sessions: SessionSummary[] = [];
  const unlisted: SessionSummary[] = [];
  for (const row of rows) {
    if (row.channel && backgroundChannels.has(row.channel)) continue;
    const id = owner(row);
    const project = id ? byId.get(id) : undefined;
    if (term && !row.title.toLowerCase().includes(term) && !(project && projectMatches(project, term)) && !inHistory(row, term)) continue;
    if (id === undefined) sessions.push(row);
    else if (!project) unlisted.push(row);
    else {
      if (!groups.has(project.id)) groups.set(project.id, []);
      groups.get(project.id)!.push(row);
    }
  }
  for (const group of [...groups.values(), unlisted, sessions]) {
    group.sort((left, right) => (right.updatedAt ?? 0) - (left.updatedAt ?? 0));
  }
  return { groups, sessions, unlisted };
}

export function sessionDay(timestamp: number | undefined, now = new Date()) {
  const midnight = new Date(now.getFullYear(), now.getMonth(), now.getDate());
  if (timestamp && timestamp >= midnight.getTime()) return '今天';
  midnight.setDate(midnight.getDate() - 1);
  return timestamp && timestamp >= midnight.getTime() ? '昨天' : '更早';
}

export function association(chat: string, agent: string, recentId?: string | null) {
  if (!chat || chat === 'new') return;
  const key = `project:${JSON.stringify([agent, chat])}`;
  try {
    if (recentId === null) window.localStorage.removeItem(key);
    else if (recentId) window.localStorage.setItem(key, recentId);
    return window.localStorage.getItem(key);
  } catch { return; }
}

export function lastProjectChat(agent: string, project: string, chat?: string) {
  const key = `project-last:${JSON.stringify([agent, project])}`;
  try {
    if (chat && chat !== 'new') window.localStorage.setItem(key, chat);
    return window.localStorage.getItem(key);
  } catch { return; }
}
