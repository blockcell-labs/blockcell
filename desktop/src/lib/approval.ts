import type { Approval, ChatMessage } from './types';

const labels = new Map([
  ['read', ['读取文件', '允许读取指定位置的内容。']],
  ['write', ['写入文件', '可能新建文件或覆盖已有内容。']],
  ['edit', ['修改文件', '将更改已有文件的内容。']],
  ['delete', ['删除文件', '删除后可能无法恢复，请核对目标。']],
  ['script', ['运行命令', '命令可能读写文件、访问网络或启动其他程序。']],
  ['skill', ['运行技能脚本', '脚本可能访问本地文件或网络。']],
  ['network', ['访问网络', '可能向外部服务发送数据。']],
  ['mcp', ['调用外部工具', '可能向外部服务发送数据或修改远端资源。']],
]);

function text(value: unknown) { return typeof value === 'string' ? value : ''; }

export function redact(value: string) {
  return value.replace(/\bBearer\s+[^\s'";]+|\bsk-[\w-]{8,}/gi, '[已隐藏]')
    .replace(/((?:api[_-]?key|password|token|secret|cookie|authorization)["']?\s*(?:[:=]\s*|\s+))(?:"[^"]*"|'[^']*'|[^\s;,]+)/gi, '$1[已隐藏]');
}

export function decodeApproval(data: Record<string, unknown>): Approval {
  const info = (data.description ?? {}) as Record<string, unknown>;
  const tool = text(data.tool_name) || text(data.tool) || '未知工具';
  const fallback = new Map([['shell', 'script'], ['shell_run', 'script'], ['exec', 'script'],
    ['read_file', 'read'], ['write_file', 'write'], ['edit_file', 'edit']]);
  const operation = text(info.operation) || fallback.get(tool) || 'other';
  const [title, why] = labels.get(operation) ?? ['执行操作', `请核对 ${tool} 的操作详情和影响范围。`];
  const items = Array.isArray(data.paths) ? data.paths.map(text).filter(Boolean) : [];
  const paths = info.path_confirmation || (!data.description && ['read', 'write', 'edit'].includes(operation)) ? items : [];
  const command = text(info.command) || text(data.command) || text(data.preview);
  const details = items.filter(item => !paths.includes(item) && (!command || (item !== command && item !== `native shell: ${command}`))).map(redact);
  const policy = text(info.sandbox_policy) || items.find(item => item.startsWith('sandbox_policy: '))?.slice('sandbox_policy: '.length);
  const elevated = [policy, ...items].some(item => /full[-_]access|sandbox escalation/i.test(item ?? ''));
  const program = text(info.program);
  const target = text(info.test_target);
  return { requestId: text(data.request_id), tool, title, why, command: redact(command), paths: paths.map(redact), details,
    program: ['Node.js', 'Python', 'npm', 'Shell'].includes(program) ? program : undefined,
    testTarget: /^[\p{L}\p{N}._ /-]{1,120}$/u.test(target) ? redact(target) : undefined,
    elevated, scope: [info.environment === 'native' ? '本机执行' : text(info.environment), policy].filter((value): value is string => !!value && /^[\w一-龥-]{1,40}$/.test(value)),
    hint: '仅授权本次操作' };
}

export function approvalsOf(msg: ChatMessage): Approval[] {
  const rest = msg.approvalHistory ?? [];
  return [...rest.filter(entry => entry.resolution), ...(msg.approval ? [msg.approval] : []), ...rest.filter(entry => !entry.resolution)];
}

export function withApprovals(msg: ChatMessage, entries: Approval[]): ChatMessage {
  const approval = entries.find(entry => !entry.resolution) ?? entries.at(-1);
  return { ...msg, approval, approvalHistory: entries.filter(entry => entry !== approval) };
}

export function decision(approval: Approval) {
  switch (approval.resolution) {
    case 'deny': return '已拒绝';
    case 'allow': return '已允许一次';
    case 'full_access': return '已通过完全访问授权';
    case 'expired': return '审批已失效';
    default: return '等待授权';
  }
}
