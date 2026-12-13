import type { ToolCall } from './types';

type Fields = Record<string, unknown>;
const fields = (value: unknown): Fields => value && typeof value === 'object' && !Array.isArray(value) ? value as Fields : {};
const sensitive = /password|passwd|secret|token|api[_-]?key|authorization|cookie|private[_-]?key|credential|^env$/i;

function display(value: unknown, limit: number): string {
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

function changes(name: string, result: Fields): ToolCall['changes'] {
  if (name === 'write_file' && Array.isArray(result.files)) {
    return result.files.slice(0, 100).flatMap(entry => fields(entry).ok === true
      ? changes(name, fields(fields(entry).result)) ?? [] : []);
  }
  const path = result.path ?? result.to;
  if (typeof path !== 'string' || !path) return [];
  let action: string | undefined;
  if (name === 'write_file' && typeof result.bytes_written === 'number') {
    action = result.status === 'created' ? '新增' : result.status === 'updated' ? '修改' : '写入';
  } else if (name === 'edit_file' && result.status === 'edited') action = '修改';
  else if (name === 'file_ops') {
    if (result.status === 'deleted') action = '删除';
    if (result.status === 'copied') action = '复制';
    if (result.status === 'moved') action = '移动';
  }
  return action ? [{ action, path: path.slice(0, 1024) }] : [];
}

export function decodeTool(data: Fields): ToolCall | null {
  const { call_id: callId, tool: name, outcome, duration_ms: elapsed } = data;
  if (typeof callId !== 'string' || !callId || typeof name !== 'string' || !name) return null;
  const id = JSON.stringify([data.turn_id, data.step, callId]);
  if (data.type === 'tool_call_start') {
    const params = fields(data.params);
    return { id, name, status: 'run', args: display(params, 240), summary: '执行中', body: '',
      environment: typeof data.environment === 'string' ? data.environment : undefined };
  }
  const result = fields(data.result);
  const partial = name === 'write_file' && Array.isArray(result.files) && result.files.some(entry => fields(entry).ok === false);
  const status = outcome === 'rejected' || outcome === 'not_started' ? 'rejected'
    : outcome === 'cancelled' ? 'cancelled' : outcome === 'unknown' ? 'unknown'
    : data.is_error === true || partial || outcome === 'failed' || outcome === 'timed_out' ? 'fail'
    : outcome === 'succeeded' || data.is_error === false ? 'ok' : 'unknown';
  const files = status === 'ok' || (partial && outcome === 'succeeded') ? changes(name, result) : [];
  const summary = partial ? '有文件写入失败' : outcome === 'timed_out' ? '执行超时'
    : status === 'ok' ? (files?.length ? `${files[0].action} ${files[0].path}${files.length > 1 ? ` 等 ${files.length} 项` : ''}` : '执行完成')
    : status === 'cancelled' ? '已取消' : status === 'unknown' ? '执行结果未确认'
    : status === 'rejected' ? '未执行' : '执行失败';
  return { id, name, status, changes: files, args: '', summary, body: display(data.result, 4096),
    duration: typeof elapsed === 'number' && elapsed >= 0 ? (elapsed < 1000 ? `${elapsed} ms` : `${(elapsed / 1000).toFixed(2)} s`) : undefined };
}

export function mergeTool(previous: ToolCall[], tool: ToolCall): ToolCall[] {
  const index = previous.findIndex(item => item.id === tool.id);
  if (index < 0) return [...previous, tool];
  const current = previous[index];
  if (current.name !== tool.name || (current.status !== 'run' && tool.status !== 'run')) return previous;
  const start = tool.status === 'run' ? tool : current;
  const end = tool.status === 'run' ? current : tool;
  const updated = [...previous];
  updated[index] = { ...end, args: start.args, environment: start.environment };
  return updated;
}
