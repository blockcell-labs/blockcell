import defaults from '../../../crates/core/src/config/team_roles.json' with { type: 'json' };

export const icons = {'i-search':'调研','i-code':'代码','i-shield':'审查','i-doc':'文档','i-tasks':'测试','i-globe':'网页','i-db':'数据','i-edit':'写作','i-spark':'助手'};
export const colors = {blue:'var(--blue)', violet:'var(--violet)', green:'var(--green)', cyan:'light-dark(#087e90, #60cddb)', amber:'var(--amber)', rust:'var(--rust)'};

export interface Member {
  icon: keyof typeof icons; color: keyof typeof colors;
  id: string; name: string; description: string; prompt: string;
  enabled: boolean; writable: boolean; provider: string; model: string;
}
export interface Team {
  leadName: string; leadPrompt: string; strategy: string; defaultMode: string;
  maxParallel: number; members: Member[];
}
export interface TeamRequest { mode: 'auto' | 'solo' | 'selected'; ids: string[] }

export function teamResult(text?: string | null): string {
  if (!text) return '';
  try {
    const result = JSON.parse(text);
    if (typeof result?.summary === 'string') {
      const lines = [result.summary];
      for (const [key, label] of [['files_changed', '改动文件'], ['tests_run', '验证']]) {
        const values = result[key];
        if (Array.isArray(values) && values.length && values.every(value => typeof value === 'string')) {
          lines.push(`${label}：${values.join('、')}`);
        }
      }
      return lines.join('\n');
    }
  } catch {}
  return text;
}

function member(source: Partial<Member>): Member {
  const builtin = defaults.find(item => item.id === source.id);
  const icon = source.icon || builtin?.icon || '';
  const color = source.color || builtin?.color || '';
  return {id:'', name:'', description:'', provider:'', model:'', enabled:false, writable:false, ...source,
    prompt: source.prompt?.trim() ? source.prompt : builtin?.prompt ?? '',
    icon: Object.hasOwn(icons, icon) ? icon as Member['icon'] : 'i-spark',
    color: Object.hasOwn(colors, color) ? color as Member['color'] : 'blue'};
}

export const builtins = defaults.map(item => member(item as Member));
export const templates = [member({name:'', enabled:true, description:''}), ...builtins,
  member({name:'测试', enabled:true, icon:'i-tasks', color:'amber', writable:true, description:'补充测试用例，覆盖边界和异常路径', prompt:'对照需求列出风险，沿用项目测试框架编写可复现的用例，给出验证步骤，区分已验证与待执行的测试。'}),
  member({name:'前端', enabled:true, icon:'i-globe', color:'blue', writable:true, description:'实现界面与交互，检查可用性', prompt:'复用已有组件和主题，覆盖加载、空态、失败和窄屏场景，保证键盘可操作。'}),
  member({name:'后端', enabled:true, icon:'i-db', color:'green', writable:true, description:'实现服务接口与数据处理', prompt:'先确认接口契约和数据边界，再实现业务逻辑，检查输入校验、并发与错误处理。'}),
  member({name:'写作', enabled:true, icon:'i-edit', color:'rust', description:'起草、润色与校对内容', prompt:'根据目标读者调整结构、语气和用词，保留事实与原意，标记需要核实的信息。'}),
];

export function copyMember(source: Member, team: Team): Member {
  const taken = new Set([team.leadName, ...team.members.flatMap(role => [role.id, role.name])].map(value => value.toLowerCase()));
  let name = source.name;
  for (let index = 2; taken.has(name.toLowerCase()); index++) name = `${Array.from(source.name).slice(0, 29).join('')}${index}`;
  return {...source, id:`role-${crypto.randomUUID().slice(0, 8)}`, name};
}

export function teamConfig(doc: Record<string, unknown> | null): Team {
  const team = (doc?.agents as {team?: Team} | undefined)?.team;
  return {leadName:team?.leadName ?? '主智能体', leadPrompt:team?.leadPrompt ?? '', strategy:team?.strategy ?? 'balanced',
    defaultMode: team?.defaultMode ?? 'auto', maxParallel: team?.maxParallel ?? 3, members:(team?.members ?? builtins).map(member)};
}

export function teamError(team: Team): string {
  if (!team.leadName.trim()) return '请填写主智能体名称';
  const aliases = new Set<string>([team.leadName.trim().toLowerCase()]);
  for (const role of team.members) {
    if (!role.name || /[\s@]/.test(role.name)) return '请填写不含空格或 @ 的智能体名称';
    if (!!role.provider !== !!role.model) return '请为智能体选择模型，或改为跟随会话';
    for (const alias of new Set([role.name.toLowerCase(), role.id])) {
      if (aliases.has(alias)) return '智能体名称或标识重复';
      aliases.add(alias);
    }
  }
  return '';
}

function prose(text: string) {
  return text.replace(/^[ \t]*>[^\n]*|(`{3,}|~{3,})[\s\S]*?(?:\1|(?![\s\S]))|(`+)[^\n]*?(?:\2|(?=\n|$))/gm,
    match => match.replace(/[^\n]/g, ' '));
}

export function teamMentions(text: string, roles: Member[]) {
  const hits: {from:number; to:number; role:Member}[] = [];
  if (!text.includes('@')) return hits;
  const aliases = roles.filter(role => role.enabled).flatMap(role => [role.name, role.id]
    .filter(Boolean).map(alias => ({role, alias:alias.toLowerCase()}))).sort((left,right) => right.alias.length - left.alias.length);
  const source = prose(text);
  for (const match of source.matchAll(/@/g)) {
    const from = match.index;
    if (hits.at(-1)?.to !== from && /[a-z0-9._%+-]/i.test(source[from-1] ?? '')) continue;
    for (const {alias,role} of aliases) {
      const to = from + 1 + alias.length;
      if (source.slice(from + 1,to).toLowerCase() !== alias || /^(?:[a-z0-9_-]|\.[a-z])/i.test(source.slice(to,to+2))) continue;
      hits.push({from,to,role});
      break;
    }
  }
  return hits;
}

export function composerToken(before: string, roles: Member[]) {
  const match = /@([^\s@，。！？、,;:：；（）()]*$)|(?:^|\s)\/([^\s@]*)$/.exec(before);
  if (!match) return null;
  const query = match[1] ?? match[2];
  const tokenStart = before.length - query.length - 1;
  const kind = before[tokenStart] as '@' | '/';
  if (prose(before)[tokenStart] !== kind) return null;
  if (kind === '@' && /[a-z0-9._%+-]/i.test(before[tokenStart-1] ?? '') &&
    teamMentions(before.slice(0, tokenStart), roles).at(-1)?.to !== tokenStart) return null;
  return {kind, query, tokenStart};
}

export function memberHint(role: Member) {
  return [role.description, role.model ? `${role.provider} / ${role.model}` : '跟随会话模型', role.writable ? '可编辑' : '只读'].filter(Boolean).join(' · ');
}

export function teamRequest(team: Team, choice: string, content: string, explicitIds?: string[]): TeamRequest {
  if (choice === 'solo') return {mode: 'solo', ids: []};
  const ids = new Set(explicitIds ?? teamMentions(content, team.members).map(hit => hit.role.id));
  if (choice !== 'auto') ids.add(choice);
  return {mode: ids.size ? 'selected' : 'auto', ids: [...ids]};
}
