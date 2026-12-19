import type {CronRun, CronScheduleInput} from './api';
import type {CronRow} from './fixtures';

export const weekdays: Record<string, string> = {
  MON:'周一', TUE:'周二', WED:'周三', THU:'周四', FRI:'周五', SAT:'周六', SUN:'周日',
};

export function localDateTime(timestamp: number): string {
  const date = new Date(timestamp);
  return new Date(timestamp - date.getTimezoneOffset() * 60000).toISOString().slice(0, 16);
}

export function matchesCronStatus(job: CronRow, status: string): boolean {
  switch (status) {
    case 'on': return job.on;
    case 'off': return !job.on;
    case 'running': return !!job.running;
    case 'attention': return !!job.requiresReview || !!job.failures || /error|fail|timedOut/i.test(job.lastStatus ?? '');
    default: return true;
  }
}

export function groupRuns(runs: CronRun[]): [string, CronRun[]][] {
  const groups = new Map<string, CronRun[]>();
  for (const run of [...runs].sort((left, right) => right.startedAtMs - left.startedAtMs)) {
    const day = localDateTime(run.startedAtMs).slice(0, 10);
    const group = groups.get(day) ?? [];
    group.push(run);
    groups.set(day, group);
  }
  return [...groups];
}

export function parseReminder(input: string, now = Date.now()) {
  const split = input.indexOf('提醒我');
  if (split < 1) return null;
  const rule = input.slice(0, split).trim().replace(/\s+/g, '');
  const message = input.slice(split + 3).trim();
  if (!message) return null;
  const draft = {message, mode:'every', minutes:'', days:[] as string[], date:'', time:'', expr:''};
  const interval = /^每隔?(\d+)分钟$/.exec(rule);
  if (interval) {
    draft.minutes = interval[1];
  } else {
    const match = /^(今天|明天|每天|工作日|每周[一二三四五六日天](?:[、,，]周?[一二三四五六日天])*)(上午|早上|下午|晚上)?(\d{1,2})(?:[:：](\d{2})|点(?:(半)|([0-9]{1,2})分)?)$/.exec(rule);
    if (!match) return null;
    const [, frequency, period, hours, clockMinutes, half, minutes] = match;
    let hour = Number(hours);
    if (period && (hour < 1 || hour > 12)) return null;
    if (period === '下午' || period === '晚上') {
      if (hour === 12) return null;
      hour += 12;
    } else if (period && hour === 12) return null;
    draft.time = `${String(hour).padStart(2,'0')}:${half ? '30' : (clockMinutes ?? minutes ?? '0').padStart(2,'0')}`;
    if (frequency === '今天' || frequency === '明天') {
      const date = new Date(now);
      if (frequency === '明天') date.setDate(date.getDate() + 1);
      draft.mode = 'once';
      draft.date = `${localDateTime(date.getTime()).slice(0, 10)}T${draft.time}`;
    } else if (frequency.startsWith('每周')) {
      draft.mode = 'weekly';
      const selected = frequency.replaceAll('天','日');
      draft.days = Object.keys(weekdays).filter(day => selected.includes(weekdays[day][1]));
    } else draft.mode = frequency === '工作日' ? 'weekdays' : 'daily';
  }
  return cronSchedule(draft, now) ? draft : null;
}

export function cronSchedule(draft: {
  mode: string; time: string; days: string[]; date: string; minutes: string; expr: string;
}, now = Date.now()): CronScheduleInput | null | undefined {
  const {mode, time, days, date, minutes, expr} = draft;
  if (mode === 'keep') return undefined;
  if (mode === 'once') {
    const at = new Date(date).getTime();
    return at > now && localDateTime(at) === date ? {at_ms:at} : null;
  }
  if (mode === 'every') return /^\d+$/.test(minutes) && Number(minutes) >= 1 && Number(minutes) <= 525600
    ? {every_seconds:Number(minutes) * 60} : null;
  if (mode === 'cron') return /^[\dA-Za-z*?,/-]+(?:\s+[\dA-Za-z*?,/-]+){5}$/.test(expr.trim())
    ? {cron_expr:expr.trim()} : null;
  if (!/^([01]\d|2[0-3]):[0-5]\d$/.test(time)) return null;
  const [hour, minute] = time.split(':').map(Number);
  const week = mode === 'weekly' ? Object.keys(weekdays).filter(day => days.includes(day)).join(',')
    : mode === 'weekdays' ? 'MON-FRI' : '*';
  return week ? {cron_expr:`0 ${minute} ${hour} * * ${week}`} : null;
}

export function describeSchedule(expr: string): string {
  const parts = /^0 (\d{1,2}) (\d{1,2}) \* \* (\S+)$/.exec(expr);
  if (!parts) return expr;
  const [, minute, hour, week] = parts;
  const days = week.split(',');
  const label = week === '*' ? '每天' : week === 'MON-FRI' ? '工作日（周一至周五）'
    : days.every(day => Object.hasOwn(weekdays, day)) ? days.map(day => weekdays[day]).join('、') : '';
  return label ? `${label} ${hour.padStart(2,'0')}:${minute.padStart(2,'0')}` : expr;
}
