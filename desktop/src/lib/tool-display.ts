export interface PlanStep {
  status?: 'pending' | 'in_progress' | 'completed';
  n: string;
  title: string;
  desc: string;
}

export type Fields = Record<string, unknown>;
export const fields = (value: unknown): Fields => value && typeof value === 'object' && !Array.isArray(value) ? value as Fields : {};
const sensitive = /password|passwd|secret|token|api[_-]?key|authorization|cookie|private[_-]?key|credential|^env$/i;

export function display(value: unknown, limit: number): string {
  function safe(item: unknown, depth: number): unknown {
    if (typeof item === 'string') return item.slice(0, limit + 1).replace(/Bearer\s+\S+/gi, 'Bearer ***');
    if (!item || typeof item !== 'object') return item;
    if (depth >= 5) return '…';
    if (Array.isArray(item)) return item.slice(0, 20).map(child => safe(child, depth + 1));
    return Object.fromEntries(Object.entries(item).slice(0, 40).map(([key, child]) =>
      [key, sensitive.test(key) ? '***' : safe(child, depth + 1)]));
  }
  const clean = safe(value, 0);
  const text = typeof clean === 'string' ? clean : JSON.stringify(clean ?? {}, null, limit > 500 ? 2 : 0);
  return text.length > limit ? `${text.slice(0, limit)}…` : text;
}

export function safeLabel(text: string) {
  return text.replace(/(?:authorization|bearer|password|passwd|secret|token|api[_-]?key|cookie|private[_-]?key|credential)\b.*/gi, '[已隐藏]')
    .replace(/(?:\b(?:sk-|gh[pousr]_|AKIA)[\w-]+|[\w+/-]{32,}={0,2}|https?:\/\/\S+)/g, '[已隐藏]');
}

export function planSteps(steps: unknown): PlanStep[] | undefined {
  if (!Array.isArray(steps) || steps.length > 64) return;
  const plan: PlanStep[] = [];
  let active = false;
  for (const raw of steps) {
    const { step, status } = fields(raw);
    if (typeof step !== 'string' || !step.trim() ||
        (status !== 'completed' && status !== 'in_progress' && status !== 'pending')) return;
    if (status === 'in_progress' && active) return;
    if (status === 'in_progress') active = true;
    plan.push({ n: String(plan.length + 1), title: safeLabel(display(step.trim().replace(/\s+/g, ' '), 180)), status,
      desc: status === 'completed' ? '已完成' : status === 'in_progress' ? '进行中' : '待处理' });
  }
  return plan;
}
