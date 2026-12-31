import type { CodeLocation, PlanStep, ToolCall } from './types';
import { workInput, workResult } from './work-log.ts';
import { readPluginProposal } from '../plugins/project.ts';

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
  if ((name === 'write_file' || name === 'apply_patch') && Array.isArray(result.files)) {
    return result.files.slice(0, 100).flatMap(entry => fields(entry).ok === true
      ? changes(name, fields(fields(entry).result)) ?? [] : []);
  }
  const path = result.path ?? result.to;
  if (typeof path !== 'string' || !path || path.length > 1024 || result.type === 'directory') return [];
  let action: string | undefined;
  if (name === 'apply_patch' && result.status === 'deleted') action = '删除';
  else if ((name === 'write_file' || name === 'apply_patch') && typeof result.bytes_written === 'number') {
    action = result.status === 'created' ? '新增' : result.status === 'updated' ? '修改' : '写入';
  } else if (name === 'edit_file' && result.status === 'edited') action = '修改';
  else if (name === 'file_ops') {
    if (result.status === 'deleted') action = '删除';
    if (result.status === 'copied') action = '复制';
    if (result.status === 'moved' && typeof result.from === 'string') {
      return [{ action: '删除', path: result.from }, { action: '移动', path }];
    }
  }
  return action ? [{ action, path }] : [];
}

const commandTools = new Set(['exec', 'shell', 'shell_run', 'shell_poll', 'exec_command', 'verify', 'write_stdin', 'job_output']);

function checkKind(params: Fields): ToolCall['checkKind'] {
  const command = params.command ?? params.cmd;
  if (typeof command !== 'string' || params.commands || /[\r\n]/.test(command)) return;
  if (/^(?:npm (?:run )?test|pnpm test|yarn test|cargo test|go test(?: \.\/\.\.\.)?|pytest|python3? -m pytest|flutter test)$/.test(command.trim())) return '测试';
  if (/^(?:(?:npm|pnpm) run build|yarn build|cargo build|go build(?: \.\/\.\.\.)?)$/.test(command.trim())) return '构建';
}

function safeLabel(text: string) {
  return text.replace(/(?:authorization|bearer|password|passwd|secret|token|api[_-]?key|cookie|private[_-]?key|credential)\b.*/gi, '[已隐藏]')
    .replace(/(?:\b(?:sk-|gh[pousr]_|AKIA)[\w-]+|[\w+/-]{32,}={0,2}|https?:\/\/\S+)/g, '[已隐藏]');
}

function codeLocations(name: string, result: Fields): CodeLocation[] | undefined {
  if (name !== 'lsp' && !commandTools.has(name)) return;
  const locations: CodeLocation[] = [];
  const seen = new Set<string>();
  const diagnostics = Array.isArray(result.diagnostics) ? result.diagnostics.slice(0, 32) : [];
  const references = name === 'lsp' && Array.isArray(result.locations) ? result.locations.slice(0, 64) : [];
  for (const raw of [...diagnostics, ...references]) {
    const item = fields(raw);
    const source = item.file ?? item.path ?? (name === 'lsp' ? result.path : undefined);
    if (typeof source !== 'string' || source.length > 512 || /[\\:\x00-\x1f\x7f]/.test(source)) continue;
    const path = source.replace(/^\.\//, '');
    if (path.split('/').some(part => !part.trim() || part.startsWith('.'))) continue;
    const { line, column } = item;
    if (typeof line !== 'number' || !Number.isSafeInteger(line) || line < 1) continue;
    const col = typeof column === 'number' && Number.isSafeInteger(column) && column > 0 ? column : undefined;
    const key = `${path}:${line}:${col ?? ''}`;
    if (seen.has(key)) continue;
    seen.add(key);
    const message = typeof item.message === 'string' ? safeLabel(item.message.slice(0, 240)) : '';
    locations.push({ path, line, column: col, message });
    if (locations.length === 16) break;
  }
  return locations.length ? locations : undefined;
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

export function latestPlan(tools: ToolCall[]) {
  for (let index = tools.length - 1; index >= 0; index--) {
    const tool = tools[index];
    if (tool.name === 'update_plan' && tool.status === 'ok' && tool.plan) return tool.plan;
  }
}

export function codingActivity(tool?: ToolCall) {
  if (!tool) return;
  if (tool.status === 'fail') return '最近一次操作失败';
  if (tool.status !== 'run') return;
  if (tool.name.includes('__')) return `正在调用 MCP · ${tool.name.split('__')[0]}`;
  if (['read_file', 'list_dir', 'grep', 'glob', 'code_intelligence', 'lsp', 'project_context'].includes(tool.name)) return '正在检查代码';
  if (['write_file', 'edit_file', 'apply_patch'].includes(tool.name)) return '正在修改文件';
  if (tool.name === 'verify') return '正在运行验证';
  if (tool.name === 'git_inspect') return '正在检查变更';
  if (tool.name === 'browse') return '正在操作浏览器';
  if (commandTools.has(tool.name)) return '正在执行命令';
}

export function decodeTool(data: Fields): ToolCall | null {
  const { call_id: callId, tool: name, outcome, duration_ms: elapsed } = data;
  if (typeof callId !== 'string' || !callId || typeof name !== 'string' || !name) return null;
  const id = JSON.stringify([data.turn_id, data.step, callId]);
  if (data.type === 'tool_call_start') {
    const params = fields(data.params);
    return { id, callId, name, status: 'run', args: name === 'update_plan' ? '' : display(params, 240), summary: '执行中', body: '',
      work: workInput(name, params, commandTools.has(name)),
      ...(commandTools.has(name) && {checkKind:checkKind(params)}),
      ...(name === 'write_file' && typeof params.content === 'string' && !params.files && {
        createdLines: params.content ? params.content.replace(/\n$/, '').split('\n').length : 0,
      }),
      environment: typeof data.environment === 'string' ? data.environment : undefined };
  }
  let result = fields(data.result);
  if (name === 'agent' && typeof data.result === 'string') {
    try { result = fields(JSON.parse(data.result)); } catch { result = {}; }
  }
  const locations = codeLocations(name, result);
  const nonzero = commandTools.has(name) && result.running !== true && typeof result.exit_code === 'number' && result.exit_code !== 0;
  const partial = name === 'write_file' && Array.isArray(result.files) && result.files.some(entry => fields(entry).ok === false);
  const status = outcome === 'rejected' || outcome === 'not_started' ? 'rejected'
    : outcome === 'cancelled' ? 'cancelled' : outcome === 'unknown' ? 'unknown'
    : data.is_error === true || nonzero || partial || outcome === 'failed' || outcome === 'timed_out' ? 'fail'
    : outcome === 'succeeded' || data.is_error === false ? 'ok' : 'unknown';
  const files = status === 'ok' || (partial && outcome === 'succeeded') ? changes(name, result) : [];
  const summary = partial ? '有文件写入失败' : outcome === 'timed_out' ? '执行超时'
    : status === 'ok' ? (files?.length ? `${files[0].action} ${files[0].path}${files.length > 1 ? ` 等 ${files.length} 项` : ''}` : '执行完成')
    : status === 'cancelled' ? '已取消' : status === 'unknown' ? '执行结果未确认'
    : status === 'rejected' ? '未执行' : '执行失败';
  const plan = name === 'update_plan' && status === 'ok' ? planSteps(result.steps) : undefined;
  return { id, callId, name, status, changes: files, locations, plan, args: '', summary, body: name === 'update_plan' ? '' : display(data.result, 4096),
    ...(name === 'plugin_project' && status === 'ok' && { pluginProposal: readPluginProposal(data.result) }),
    work: workResult(name, result),
    ...(commandTools.has(name) && result.running !== true && !result.timed_out && typeof result.exit_code === 'number' && {exitCode:result.exit_code}),
    ...(name === 'agent' && (status === 'ok' || status === 'unknown') && typeof result.task_id === 'string' && {taskId:result.task_id}),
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
  updated[index] = { ...end, args: start.args, environment: start.environment, checkKind: start.checkKind,
    work: { ...start.work, ...end.work } };
  if (end.changes?.length === 1 && end.changes[0].action === '新增') updated[index].createdLines = start.createdLines;
  return updated;
}
