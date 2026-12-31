import type { ChatMessage, ToolCall } from './types';
import { artifactPath } from './artifacts.ts';

type Fields = Record<string, unknown>;
export const toolActions: ReadonlyMap<string, string> = new Map(Object.entries({
  read_file: '读取文件', list_dir: '查看目录', grep: '搜索代码', glob: '查找文件',
  write_file: '写入文件', edit_file: '修改文件', apply_patch: '修改文件', file_ops: '操作文件',
  lsp: '分析代码', code_intelligence: '分析代码', project_context: '检查项目', git_inspect: '检查变更',
  browse: '浏览网页', web_fetch: '读取网页', web_search: '搜索网页', agent: '分派任务', update_plan: '更新计划',
  spawn_agent: '分派编程任务', send_message: '发送团队消息', list_agents: '查看团队', wait_agent: '等待成员汇报',
  memory_search: '检索记忆', memory_query: '检索记忆', knowledge_search: '检索知识', knowledge_query: '检索知识',
}));
const unsafe = /[\p{Cc}\p{Cf}]|password|passwd|secret|token\s*[:=]|api[_-]?key|authorization|bearer\s|cookie|credential|private[_-]?key|\b(?:sk-|gh[pousr]_|AKIA)[\w-]+|[\w-]{32,}/iu;
const positive = (value: unknown): value is number => typeof value === 'number' && Number.isSafeInteger(value) && value > 0;

function query(value: unknown) {
  if (typeof value !== 'string' || value.length > 100 || unsafe.test(value) || /[:=;`{}<>@]|(?:^|\s)(?:\/|~|\.\.)|\btoken\s+\S/i.test(value)) return;
  return value.trim();
}

function commandLabel(value: unknown) {
  if (typeof value !== 'string' || value.length > 200 || /[\r\n]/.test(value)) return;
  const match = /^(?:(?:npm|pnpm|yarn) (?:run )?(?:test|build|lint|install|ci)|cargo (?:test|build|check|clippy|fmt)|go (?:test|build)(?: \.\/\.\.\.)?|flutter (?:test|analyze)|(?:python3? -m )?pytest|git (?:status|diff|log|show))(?: |$)/.exec(value.trim());
  if (match) return match[0].trim();
  return /^(?:node|python3?|bash|sh|zsh|npm|pnpm|yarn|cargo|go|git|rg|make|rustc|docker|pip3?)(?= |$)/.exec(value.trim())?.[0];
}

export function workInput(name: string, params: Fields, command: boolean): ToolCall['work'] {
  if (command) {
    const target = commandLabel(params.command ?? params.cmd);
    const action = /test(?: \.\/\.\.\.)?$/.test(target ?? '') ? '运行测试' : /build(?: \.\/\.\.\.)?$/.test(target ?? '') ? '构建项目'
      : / (install|ci)$/.test(target ?? '') ? '安装依赖' : target?.startsWith('git ') ? '检查变更'
      : name === 'verify' ? '运行验证' : '运行命令';
    return { target, action };
  }
  if (['grep','glob','web_search','agent'].includes(name)) {
    const target = query(name === 'agent' ? params.subagent_type : name === 'web_search' ? params.query : params.pattern);
    return { target: target && name === 'grep' ? `“${target}”` : target };
  }
  if (name === 'web_fetch' || name === 'browse') {
    if (typeof params.url !== 'string') return;
    try {
      const url = new URL(params.url);
      if (/^https?:$/.test(url.protocol) && !unsafe.test(url.hostname)) return { target: url.hostname };
    } catch { return; }
  }
  if (name === 'git_inspect') {
    const op = params.operation ?? params.action;
    if (typeof op === 'string' && /^(status|diff|log|show|branch|diff_stat|staged)$/.test(op)) return {target:`git ${op}`};
  }
  if (!['read_file','list_dir','write_file','edit_file','apply_patch','file_ops','lsp','code_intelligence'].includes(name)) return;
  const batch = params.paths ?? params.files;
  const values = Array.isArray(batch) ? batch.slice(0, 10) : [params.path ?? (name === 'list_dir' ? '.' : undefined)];
  const paths = values.map(value => value?.path ?? value).filter((path): path is string => typeof path === 'string' && path.length <= 1024);
  const line = name === 'read_file' ? params.offset : params.line;
  return { paths, ...(positive(line) && {line}) };
}

export function workResult(name: string, result: Fields): ToolCall['work'] {
  if (name === 'list_dir' && Array.isArray(result.entries)) return { detail: `${result.entries.length} 项` };
  if ((name === 'grep' || name === 'glob') && (result.count === 0 || positive(result.count))) {
    return { detail: `${result.truncated === true ? '至少 ' : ''}${result.count} ${name === 'grep' ? '处匹配' : '个文件'}` };
  }
  if (name === 'read_file') {
    const {start_line: line, end_line: end} = result;
    if (result.unchanged === true) return {detail:'未变化'};
    if (positive(line)) return {line, ...(positive(end) && end > line && {end})};
  }
}

function relative(raw: string, root?: string) {
  let path = raw.replaceAll('\\', '/');
  if (root && path.startsWith(`${root}/`)) path = path.slice(root.length + 1);
  if (/^(?:~|\/|[A-Za-z]:)|[?*<>|%#]|[\p{Cc}\p{Cf}]|\b(?:sk-|gh[pousr]_|AKIA)[\w-]+|(?:password|token|key|secret)=/iu.test(path)) return;
  return artifactPath(path);
}

const states = { run:'进行中', fail:'失败', cancelled:'已取消', rejected:'未执行', unknown:'未确认' };

type ProcessBlock = {kind:'phase'; text:string} | {kind:'work'; tools:ToolCall[]};

export function processBlocks(tools: ToolCall[] = [], phases: ChatMessage['phases'] = []) {
  const blocks: ProcessBlock[] = [];
  let start = 0;
  function group(end: number) {
    const calls = tools.slice(start,end).filter(call => !call.taskId);
    if (calls.length) blocks.push({kind:'work',tools:calls});
    start = end;
  }
  for (const phase of phases) {
    group(phase.after);
    blocks.push({kind:'phase',text:phase.text});
  }
  group(tools.length);
  return blocks;
}

export function workTitle(tools: ToolCall[]) {
  const actions = new Map<string,number>();
  let errors = 0;
  for (const tool of tools) {
    const {action} = workRow(tool);
    actions.set(action,(actions.get(action) ?? 0) + 1);
    if (tool.status === 'fail' || tool.status === 'rejected') errors++;
  }
  const titles = [...actions].sort((left,right) => right[1] - left[1]).slice(0,3)
    .map(([action,count]) => `${action} ${count} 次`);
  if (actions.size > 3) titles.push(`共 ${tools.length} 次操作`);
  if (errors) titles.push(`${errors} 项异常`);
  return titles.join(' · ');
}

export function workRow(tool: ToolCall, root?: string) {
  const {name, status, work, changes} = tool;
  if (name.includes('__')) {
    const target = name.replace('__', ' · ');
    return {action:'调用 MCP', target, title:target, detail:status === 'ok' ? tool.duration ?? '完成' : states[status]};
  }
  const change = changes?.length === 1 ? changes[0] : undefined;
  const action = change ? `${change.action === '新增' ? '新建' : change.action}文件` : work?.action ?? toolActions.get(name)
    ?? (name.startsWith('mcp') ? '调用 MCP' : name.startsWith('memory_') ? '处理记忆' : name.startsWith('knowledge_') ? '处理知识' : '调用工具');
  const paths = work?.paths?.length ? work.paths : changes?.map(change => change.path) ?? [];
  const directory = name === 'list_dir';
  const safe = paths.map(raw => directory && (raw === '.' || raw === './') ? '.' : relative(directory ? raw.replace(/\/$/, '') : raw, root));
  const path = safe[0];
  const line = work?.line;
  const range = line ? `:${line}${work?.end ? `-${work.end}` : ''}` : '';
  const target = path ? `${path}${directory ? '/' : range}${paths.length > 1 ? ` 等 ${paths.length} 个` : ''}` : work?.target ?? '';
  const detail = status === 'ok' ? work?.detail ?? tool.duration ?? '完成' : states[status];
  return {action, target, detail, line, path: directory || change?.action === '删除' ? undefined : path,
    title: paths.length > 1 ? safe.filter(Boolean).join('\n') : target};
}
