import type { ToolCall } from './types';

export function projectLocation(raw: string) {
  if (raw.length > 1024) return;
  const match = /^(?:\.\/)?([\p{L}\p{N}_@+-][\p{L}\p{N}_@+./-]*\.[a-zA-Z0-9]{1,16})(?::([1-9]\d{0,6})(?::([1-9]\d{0,6}))?)?$/u.exec(raw);
  if (!match || match[1].split('/').some(part => !part || part.startsWith('.'))) return;
  return { path: match[1], line: Number(match[2] ?? 1), column: match[3] ? Number(match[3]) : undefined };
}

export function checksAfterWrite(tools: ToolCall[]) {
  const checks = new Map<string, boolean>();
  for (const tool of tools) {
    if (tool.changes?.length || tool.taskId) checks.clear();
    if (tool.exitCode === undefined || !['ok','fail'].includes(tool.status)) continue;
    const kind = tool.checkKind;
    if (kind) checks.set(kind, tool.status === 'ok' && tool.exitCode === 0 && checks.get(kind) !== false);
  }
  return Array.from(checks, ([kind, ok]) => `${kind}命令${ok ? '通过' : '失败'}`);
}
