export type McpAgent = Directory['agents'][number];

export function serviceTools(tools: string[], name: string) {
  const prefix = `${name}__`;
  return tools.filter(tool => tool.startsWith(prefix)).map(tool => tool.slice(prefix.length));
}

export function serviceAccess(server: Server, agent?: McpAgent) {
  const {name, state} = server;
  const full = !!agent?.activeServers.includes(name);
  const active = serviceTools(agent?.activeTools ?? [], name);
  const selected = serviceTools(agent?.tools ?? [], name);
  const configured = !!agent?.servers.includes(name);
  const pending = full !== configured || (!full && (active.length !== selected.length || active.some(tool => !selected.includes(tool))));
  const blocked = !agent || agent.blocked;
  const allowed = server.tools.filter(method => !agent?.deniedTools?.includes(`${name}__${method}`));
  const tools = blocked ? [] : allowed.filter(method => full || active.includes(method));
  const pendingLabel = !configured && !selected.length ? '撤销待生效 · 仍有访问权限' : '授权待生效';
  const access = blocked ? '插件未启用' : pending ? pendingLabel : full ? '已授权全部工具'
    : active.length ? `部分授权 · ${server.tools.filter(tool => active.includes(tool)).length}/${server.tools.length} 个工具` : '未授权';
  const reason = blocked ? '插件未启用' : state !== 'connected' ? labels[state]
    : !server.tools.length ? '未发现工具' : tools.length ? '' : pending ? pendingLabel
    : !allowed.length || full || active.some(tool => server.tools.includes(tool)) ? '策略已禁用' : '未授权';
  return {name, tools, reason, access, pending, selected, configured};
}

export function accessSummary(services: {enabled:boolean; reason:string}[]) {
  const available = services.filter(service => service.enabled).length;
  const waiting = services.filter(service => service.reason === '未授权').length;
  return [available || !waiting ? `${available} 个可用` : '', waiting ? `${waiting} 个待授权` : ''].filter(Boolean).join(' · ');
}

export function chatServices(data: Directory | undefined, agentId: string, disabled: string[]) {
  const agent = data?.agents.find(entry => entry.id === agentId);
  return (data?.servers ?? []).map(server => {
    const access = serviceAccess(server, agent);
    return {...access, enabled: !access.reason && !disabled.includes(server.name)};
  });
}

export interface Definition {
  name: string;
  type?: 'stdio' | 'streamable-http' | 'http';
  url?: string;
  headers?: Record<string, string | null>;
  command?: string;
  args?: string[];
  env?: Record<string, string | null>;
  cwd?: string | null;
  enabled?: boolean;
  autoStart?: boolean | null;
  startupTimeoutSecs?: number | null;
  callTimeoutSecs?: number | null;
}

export const labels = {
  connected: '已连接', error: '连接异常', off: '已停用', pending: '待生效', idle: '未连接',
  connecting: '连接中', blocked: '插件被禁用',
};
export interface Server {
  failure?: 'spawn' | 'timeout' | 'handshake' | 'exit' | 'auth' | null;
  url?: string | null;
  name: string; command: string; enabled: boolean; autoStart: boolean; state: keyof typeof labels; tools: string[]; source: string;
}
export interface Directory {
  version: string;
  pending: boolean;
  servers: Server[];
  defaults: {autoStart: boolean; startupTimeoutSecs: number; callTimeoutSecs: number};
  expected: {id: string; servers: string[]; tools: string[]}[];
  invalid: string[];
  agents: {id: string; servers: string[]; tools: string[]; blocked: boolean; activeServers: string[]; activeTools: string[]; deniedTools?: string[]}[];
}

export const templates = [
  ['http', 'Streamable HTTP', '使用服务地址和请求头连接'],
  ['github', 'GitHub', '仓库、议题和拉取请求'], ['filesystem', '本地文件', '限定可访问的文件夹'],
  ['sqlite', 'SQLite', '本地数据库'], ['postgres', 'PostgreSQL', '数据库连接'],
  ['puppeteer', 'Puppeteer', '浏览器自动化'], ['custom', '自定义', '配置本机 stdio 服务'],
] as const;

export function template(name: string): Definition {
  if (name === 'http') return {name:'',type:'streamable-http',url:''};
  if (name === 'sqlite') return {name, command: 'uvx', args: ['mcp-server-sqlite', '--db-path', '']};
  if (name === 'custom' || !templates.some(([key]) => key === name)) return {name: name === 'custom' ? '' : name, command: ''};
  const args = ['-y', `@modelcontextprotocol/server-${name}`];
  if (name === 'filesystem' || name === 'postgres') args.push('');
  return {name, command: 'npx', args, env: name === 'github' ? {GITHUB_PERSONAL_ACCESS_TOKEN: ''} : {}};
}

export function parseServer(text: string): Definition {
  const entries = parseServers(text);
  if (entries.length !== 1) throw new Error('请选择单个服务进行编辑。');
  return entries[0];
}

function record(value: unknown): value is Record<string, unknown> {
  return !!value && typeof value === 'object' && !Array.isArray(value);
}

export function parseServers(text: string): Definition[] {
  let data: unknown;
  try { data = JSON.parse(text); } catch { throw new Error('JSON 格式错误，请检查引号和逗号。'); }
  if (!record(data)) throw new Error('请粘贴单个服务或 mcpServers 对象。');
  if (!('mcpServers' in data)) return [validateServer(data as unknown as Definition)];
  if (Object.keys(data).length !== 1 || !record(data.mcpServers)) throw new Error('请只导入 mcpServers 对象。');
  const entries = Object.entries(data.mcpServers);
  if (!entries.length || entries.length > 100) throw new Error('mcpServers 应包含 1 至 100 个服务。');
  return entries.map(([name, value], index) => {
    if (!record(value) || ('name' in value && value.name !== name)) throw new Error(`第 ${index+1} 项服务格式错误或名称不一致。`);
    try { return validateServer({...value, name}); }
    catch (error) { throw new Error(`第 ${index+1} 项：${(error as Error).message}`); }
  });
}

export function isHttp(data: Definition) {
  return data.type === 'streamable-http' || data.type === 'http' || data.url !== undefined;
}

function validateServer(data: Definition): Definition {
  if (!data || typeof data.name !== 'string' || !/^[\p{L}\p{N}_-][\p{L}\p{N}_.-]*$/u.test(data.name) || /__|_$/.test(data.name)) {
    throw new Error('请填写服务标识 name，不能包含空格、路径、双下划线或结尾下划线。');
  }
  if (data.type !== undefined && !['stdio','streamable-http','http'].includes(data.type)) throw new Error('仅支持 stdio 和 Streamable HTTP，不支持旧版 SSE。');
  const http = isHttp(data);
  const keys = ['name','type','enabled','autoStart','startupTimeoutSecs','callTimeoutSecs',...(http ? ['url','headers'] : ['command','args','cwd','env'])];
  if (Object.keys(data).some(key => !keys.includes(key)) || (http && data.type === 'stdio')) throw new Error('存在不支持的字段，请勿混用 HTTP 地址和 stdio 启动配置。');
  if (http) {
    data.type = 'streamable-http';
    if (typeof data.url !== 'string' || !/^https?:\/\//i.test(data.url) || /[\s?#]/.test(data.url)) throw new Error('请填写完整的 HTTP(S) 服务地址，不含查询参数或片段。');
    let url: URL;
    try { url = new URL(data.url); } catch { throw new Error('服务地址格式错误。'); }
    if (url.username || url.password) throw new Error('请在请求头中配置凭据，不要写入地址。');
    if (url.protocol === 'http:' && !/^(?:localhost|127(?:\.\d+){3}|\[::1\])$/.test(url.hostname)) throw new Error('仅本机地址允许 HTTP，其他地址请使用 HTTPS。');
    if (data.headers !== undefined && !record(data.headers)) throw new Error('headers 应为请求头键值对象。');
    const seen = new Set<string>();
    for (const [key,value] of Object.entries(data.headers ?? {})) {
      const lower = key.toLowerCase();
      if (!/^[\w!#$%&'*+.^`|~-]+$/.test(key) || seen.has(lower) || lower.startsWith('mcp-') ||
        ['host','content-length','connection','transfer-encoding','accept','content-type','upgrade','te','trailer','origin','proxy-authorization','proxy-connection'].includes(lower)) throw new Error('请求头名称重复、无效或为协议保留字段。');
      if (typeof value !== 'string' || !value.trim() || /[^\t\x20-\x7e]/.test(value)) throw new Error('请求头值须为非空 ASCII 字符串，不能包含换行。');
      seen.add(lower);
    }
  } else if (typeof data.command !== 'string' || !data.command.trim() || /[\r\n\0]/.test(data.command)) throw new Error('请填写启动命令。');
  if (data.args !== undefined && (!Array.isArray(data.args) || data.args.some(arg => typeof arg !== 'string'))) throw new Error('args 必须是字符串数组。');
  if (data.env !== undefined && (!data.env || typeof data.env !== 'object' || Array.isArray(data.env) || Object.entries(data.env).some(([key,value]) => !key.trim() || key.includes('=') || typeof value !== 'string'))) throw new Error('env 必须是字符串键值对象。');
  if ((data.cwd != null && typeof data.cwd !== 'string') || (data.enabled !== undefined && typeof data.enabled !== 'boolean') || (data.autoStart != null && typeof data.autoStart !== 'boolean')) throw new Error('请检查工作目录与启动选项。');
  if ([data.startupTimeoutSecs, data.callTimeoutSecs].some(value => value != null && (!Number.isSafeInteger(value) || value < 1 || value > 86400))) throw new Error('超时应为 1 至 86400 的整数。');
  return data;
}

type SkillDependencies = {status: string; mcpTools?: string[]; mcpChoices?: string[]; unavailable?: string};

export function skillIssue(skill: SkillDependencies, data: Directory | undefined, agent: string) {
  const required = issueFor(skill.mcpTools, data, agent);
  if (required || !skill.mcpChoices?.length) return required;
  const choices = skill.mcpChoices.map(tool => issueFor([tool], data, agent));
  return choices.every(Boolean) ? choices[0] : undefined;
}

export function skillState(skill: SkillDependencies, data: Directory | undefined, agent: string) {
  if (skill.unavailable || skill.status === 'config' || skillIssue(skill, data, agent)) return 'config';
  return skill.status === 'on' ? 'on' : 'off';
}

export function requiredTools(tools: string[]) {
  return [...new Set(tools.filter(tool => {
    const [name, method, extra] = tool.split('__');
    return name && method && extra === undefined && !/[\s/\\]/.test(name) && !/\s/.test(method);
  }))];
}

export function issueFor(tools: string[] | undefined, data: Directory | undefined, agent: string) {
  if (!tools?.length) return;
  if (!data) return {name:'', action:'inspect', label:'MCP 依赖待检查'};
  const grants = data.agents.find(entry => entry.id === agent);
  for (const tool of tools ?? []) {
    const [name, method] = tool.split('__');
    if (!grants || grants.blocked) return {name, action:'inspect', label:'当前智能体未启用 MCP 插件'};
    const server = data.servers.find(entry => entry.name === name);
    if (!server) return {name, action: 'add', label: `配置 ${name} MCP`};
    if (server.state === 'pending') return {name, action: 'inspect', label: `${name} 待重启`};
    if (server.state === 'blocked') return {name, action: 'inspect', label: 'MCP 插件被禁用'};
    if (server.state !== 'connected') return {name, action: 'inspect', label: `${name} · ${labels[server.state]}`};
    const saved = grants.servers.includes(name) || grants.tools.includes(tool);
    const active = (grants.activeServers ?? grants.servers).includes(name) || (grants.activeTools ?? grants.tools).includes(tool);
    if (saved !== active) return {name,action:'inspect',label:active ? '待撤销授权' : '待授权生效'};
    if (!active) return {name, action: 'grant', label: `授权 ${name}`};
    if (server.state === 'connected' && !server.tools.includes(method)) return {name, action: 'inspect', label: `缺少工具 ${method}`};
  }
}
