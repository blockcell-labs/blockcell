import type { TaskCard } from './fixtures';
import type { ToolCall } from './types';

export interface Collaboration {
  name: string;
  model: string;
  provider: string;
  project?: string | null;
  tokens?: number | null;
  calls: number;
  steps: {tool: string; path?: string | null; success: boolean | null; elapsed_ms?: number | null}[];
  files: string[];
}

export function assignedTasks(tools: ToolCall[], tasks: TaskCard[]) {
  const ids = new Set(tools.flatMap(tool => tool.name === 'agent' && tool.taskId ? [tool.taskId] : []));
  return tasks.filter(task => task.agentType && ids.has(task.id));
}

export function relativeFile(path: string) {
  return !!path && path.length <= 1024 && !/[\\:\x00-\x1f\x7f]/.test(path) &&
    path.split('/').every(part => !!part && part !== '.' && part !== '..');
}

export function teamSummary(tasks: TaskCard[]) {
  const failed = tasks.filter(task => task.state === 'fail').length;
  const cancelled = tasks.filter(task => task.state === 'cancelled').length;
  const active = tasks.filter(task => !task.terminal).length;
  const files = new Set(tasks.flatMap(task => task.collaboration?.files ?? []));
  const started = Math.min(...tasks.map(task => task.created ?? NaN));
  const ended = Math.max(...tasks.map(task => task.completed ?? NaN));
  return [active ? `${active} 个任务进行中` : `${tasks.length} 个协作任务${failed || cancelled ? '已结束' : '已完成'}`,
    failed && `${failed} 项失败`, cancelled && `${cancelled} 项已停止`,
    !active && ended >= started && `耗时 ${Math.max(1,Math.round((ended-started)/1000))} 秒`,
    files.size && `修改 ${files.size} 个文件`].filter(Boolean).join(' · ');
}
