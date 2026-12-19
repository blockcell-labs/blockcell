import type { TaskCard } from './fixtures';

export const internalChannel = (channel?: string) => channel === 'ghost' || channel === 'heartbeat' || channel === 'system';

export const taskRanges = [{value:'all', label:'全部时间'}, {value:'1', label:'今天'}, {value:'7', label:'最近 7 天'}, {value:'30', label:'最近 30 天'}];

export function taskWindow(tasks: TaskCard[], range = 'all', now = new Date()) {
  if (range === 'all') return tasks;
  const start = new Date(now.getFullYear(), now.getMonth(), now.getDate() - Number(range) + 1).getTime();
  return tasks.filter(task => task.created !== undefined && task.created >= start && task.created <= now.getTime());
}

export function recentTasks(tasks: TaskCard[], now = Date.now()) {
  const timestamp = (task: TaskCard) => task.completed ?? task.created ?? 0;
  let read = 0;
  return tasks.filter(task => task.state !== 'cancelled' && !internalChannel(task.originChannel))
    .sort((left, right) => Number(!!right.unread) - Number(!!left.unread) || timestamp(right) - timestamp(left))
    .filter(task => task.unread || task.state === 'run' || task.state === 'wait' ||
      (task.state === 'done' && timestamp(task) >= now - 86400000 && read++ < 10));
}

export function taskSummary(tasks: TaskCard[]) {
  const totals = (field: 'totalTokens' | 'totalTools') => {
    const values = tasks.flatMap(task => {
      const value = task[field];
      return value !== undefined && Number.isSafeInteger(value) && value >= 0 ? [value] : [];
    });
    return { count: values.length, value: values.length ? values.reduce((sum, value) => sum + value, 0) : undefined };
  };
  const done = tasks.filter(task => task.state === 'done').length;
  const ended = done + tasks.filter(task => task.state === 'fail').length;
  const tokens = totals('totalTokens');
  const tools = totals('totalTools');
  return { success: ended ? `${Number((100 * done / ended).toFixed(1))}%` : '—', done, ended,
    tokens: tokens.value, tokenReports: tokens.count, tools: tools.value, toolReports: tools.count };
}
