/** 时间/体积/文本格式化。桌面端所有"多久之前""多大"都走这里，避免各页各写一套。 */

const MINUTE = 60_000;
const HOUR = 60 * MINUTE;
const DAY = 24 * HOUR;

export function parseTime(value: string | number | null | undefined): Date | null {
  if (value === null || value === undefined || value === '') return null;
  let date: Date;
  if (typeof value === 'number') {
    // 网关的时间戳单位不统一：进化记录给秒（created_at），定时任务给毫秒（nextRunAtMs）。
    // 1e12 毫秒约等于 2001 年，比它小的一律当秒，否则会渲染成 1970 年。
    date = new Date(value < 1e12 ? value * 1000 : value);
  } else {
    date = new Date(value);
  }
  return Number.isNaN(date.getTime()) ? null : date;
}

/** 相对时间：刚刚 / 3 分钟前 / 2 小时前 / 昨天 09:20 / 12-08 */
export function relativeTime(value: string | number | null | undefined): string {
  const date = parseTime(value);
  if (!date) return '—';
  const diff = Date.now() - date.getTime();
  if (diff < 0) return clockTime(date);
  if (diff < MINUTE) return '刚刚';
  if (diff < HOUR) return `${Math.floor(diff / MINUTE)} 分钟前`;
  if (diff < DAY) return `${Math.floor(diff / HOUR)} 小时前`;
  if (diff < 2 * DAY) return `昨天 ${clockTime(date)}`;
  if (diff < 7 * DAY) return `${Math.floor(diff / DAY)} 天前`;
  return `${date.getMonth() + 1}-${String(date.getDate()).padStart(2, '0')}`;
}

export function clockTime(value: string | number | Date): string {
  const date = value instanceof Date ? value : parseTime(value);
  if (!date) return '—';
  return `${String(date.getHours()).padStart(2, '0')}:${String(date.getMinutes()).padStart(2, '0')}`;
}

/** 未来时间：2 分钟后 / 16 小时后 / 明天 08:45 / 周五 17:30 */
export function untilTime(value: number | null | undefined): string {
  if (!value) return '—';
  const diff = value - Date.now();
  if (diff <= 0) return '即将触发';
  if (diff < MINUTE) return '不到 1 分钟';
  if (diff < HOUR) return `${Math.round(diff / MINUTE)} 分钟后`;
  if (diff < DAY) return `${Math.round(diff / HOUR)} 小时后`;
  return `${Math.round(diff / DAY)} 天后`;
}

export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 0) return '—';
  if (bytes < 1024) return `${bytes} B`;
  const units = ['KB', 'MB', 'GB', 'TB'];
  let value = bytes / 1024;
  let unit = 0;
  while (value >= 1024 && unit < units.length - 1) {
    value /= 1024;
    unit += 1;
  }
  return `${value < 10 ? value.toFixed(1) : Math.round(value)} ${units[unit]}`;
}

export function formatDuration(ms: number | null | undefined): string {
  if (ms === null || ms === undefined || ms < 0) return '—';
  if (ms < 1000) return `${ms}ms`;
  const seconds = ms / 1000;
  if (seconds < 60) return `${seconds.toFixed(seconds < 10 ? 1 : 0)}s`;
  const minutes = Math.floor(seconds / 60);
  const rest = Math.round(seconds % 60);
  return `${minutes}m ${rest}s`;
}

/** 从 "正在处理 40%" 这类文本里抠百分比，抠不到返回 null */
export function percentFrom(text: string | null | undefined): number | null {
  if (!text) return null;
  const match = /(\d{1,3})\s*%/.exec(text);
  if (!match) return null;
  const value = Number(match[1]);
  return value >= 0 && value <= 100 ? value : null;
}

export function truncate(text: string, max: number): string {
  const clean = text.replace(/\s+/g, ' ').trim();
  return clean.length <= max ? clean : `${clean.slice(0, max - 1)}…`;
}

/** "logs/agent.log" → "logs"；"a.txt" → "."（工作区根） */
export function dirOf(path: string): string {
  const clean = path.replace(/^\.?\/+/, '').replace(/\/+$/, '');
  const at = clean.lastIndexOf('/');
  return at <= 0 ? '.' : clean.slice(0, at);
}
