import type { InstalledPackage, PreviewResult } from './packages';

export function previewDiagnostic(result?: PreviewResult) {
  switch (result) {
    case 'empty': return { message: '预览未生成界面', repair: '请检查 mount(container) 是否同步渲染内容，不要等待外部服务后才显示界面。' };
    case 'failed': return { message: '预览加载失败', repair: '请检查模块初始化、activate、视图 ID 与清单是否一致，以及 mount 的返回值。' };
    case 'startupError': return { message: '预览初始化出现未处理的错误', repair: '请检查初始化异步任务和 Promise 错误处理，离线或未授权时应保留可操作的界面。' };
    case 'timedOut': return { message: '预览启动超过 5 秒', repair: '请检查阻塞初始化的循环和等待，在挂载界面后再异步加载数据。' };
    case 'unavailable': return { message: '系统 WebKit 未能加载预览，请重启桌面端后重试。' };
  }
}

export function projectInstallIssue(installed: Pick<InstalledPackage, 'source' | 'origin'> | undefined, agent: string, chat: string, recent?: string) {
  if (!recent || !agent || !chat.trim() || chat === 'new') return '未能关联原项目对话，请重新打开项目。仍可预览或导出 ZIP。';
  if (!installed) return;
  if (installed.source === 'unknown') return '已安装的同标识插件未通过校验，请先在插件中心处理。';
  const link = installed.origin;
  if (installed.source !== 'project' || link?.agent !== agent || link.chat !== chat || link.recent !== recent) {
    return '同标识插件来自其他来源，不能覆盖。请从原渠道更新，或新建项目会话生成独立插件。';
  }
}

export function upgradePrompt(draft: string, version: string, installed = true, batch = false) {
  if (!/^[a-f0-9]{8}-(?:[a-f0-9]{4}-){3}[a-f0-9]{12}$/.test(draft) || !/^[0-9]+\.[0-9]+\.[0-9]+[-+.a-zA-Z0-9]*$/.test(version)) throw Error('插件标识或版本无效');
  const folder = batch ? `子目录 plugin-${draft}/` : '项目根目录';
  return `请先读取${folder}的 manifest.json、main.js 和 styles.css，在原目录修改，保持标识 local.generated.${draft} 和作者不变。${installed ? '已安装' : '当前项目'}版本为 ${version}，请递增版本号，说明权限变化，不安装、不启用、不执行。我的修改需求：`;
}

export function diagnosticLocation(error: string) {
  return /^main\.js:([1-9]\d{0,6}):([1-9]\d{0,6}) /.exec(error);
}

export function repairPrompt(error: string) {
  const location = diagnosticLocation(error);
  const issue = location ? `请从 main.js:${location[1]}:${location[2]} 开始检查模块语法、单文件依赖和 activate 入口。`
    : '请检查插件目录、清单、文件和版本号。';
  return `当前插件校验未通过。${issue}请在原插件目录修复，保留插件标识和已有功能，不安装或运行插件。`;
}

export function wantsPlugin(input: string): boolean {
  const text = input.trim().split(/[\n|：:]/, 1)[0];
  const intent = text.split(/插件|\bplugins?\b/i, 1)[0];
  if (!text || text.startsWith('/') || /不要|不需要|不用|别做|先别|暂不|如何|怎么|是否|方案|只[想要]?讨论|\bhow to\b/i.test(intent) || /[?？]|插件(?:的)?方案/.test(text)) return false;
  if (/浏览器|插件(?:市场|中心|架构|系统|平台|开发教程)|\b(?:chrome|firefox|safari|vs\s*code|wordpress|obsidian|figma|jetbrains)\b/i.test(text)) return false;
  return /(?:创建|生成|开发|制作|做成|[做写]\s*(?:[一二两三四五六七八九十\d]+|个|几|多)).{0,80}插件|\b(?:build|create|make|develop)\b.{0,80}\bplugins?\b/i.test(text);
}

export function pluginProjectName(input: string) {
  const name = input.match(/(?:创建|生成|开发|制作|做|写)(?:一个|个|一款)?\s*([\p{L}\p{N} _-]{1,32}?)\s*插件/u)?.[1]?.trim();
  return name && !/^(?:BlockCell|[一二两三四五六七八九十几多\d]*[个款])$/i.test(name) ? name : '新插件';
}

export type PluginEntry = { name: string; draft: string };

export function checkedNames(names: unknown): string[] {
  if (!Array.isArray(names) || !names.length || names.length > 8 || names.some(name => typeof name !== 'string' || !name.trim() || name.length > 40 || /[\p{Cc}\\/:|]/u.test(name))) {
    throw Error('请列出 1–8 个插件名称，每个名称不超过 40 个字符');
  }
  const normalized = names.map(name => name.trim());
  if (new Set(normalized.map(name => name.replace(/\s/g, '').toLowerCase())).size !== names.length) throw Error('插件名称重复，请分别命名');
  return normalized;
}

export function pluginNames(input: string): string[] {
  const match = input.match(/([一二两三四五六七八九十\d]+)\s*[个款]\s*(?:独立的?)?插件/i);
  const number = match?.[1].replace('两', '二');
  const count = number && (/^\d+$/.test(number) ? Number(number) : '〇一二三四五六七八九十'.indexOf(number));
  const body = input.slice(input.indexOf('插件') + 2).replace(/^[\s：:，,]*(?:分别是|包括|分别为)?[\s：:]*/, '');
  const rows = body.split('\n').flatMap(line => {
    const value = line.match(/^\s*\|\s*([^|]+)\|/)?.[1]?.trim();
    if (value) return /^(?:[- :]+|名称|插件|插件名|插件名称)$/.test(value) ? [] : [value];
    const item = line.match(/^\s*(?:[-*]|\d+[.、)])\s*(.+?)(?:[：:]|$)/)?.[1];
    return item ? [item] : [];
  });
  const names = rows.length ? rows : body.split('\n')[0].replace(/[。；;]$/, '').split(/[、，,；;]/).filter(Boolean);
  if (typeof count === 'number' && count !== 1 && count !== names.length) throw Error('插件数量与名称不一致，请逐个列出名称（最多 8 个）');
  if (count === 1 || (count === undefined && !/分别|多个|几个|一批/.test(input))) return [pluginProjectName(input)];
  if (names.length < 2) throw Error('请分别列出要创建的插件名称（最多 8 个）');
  return checkedNames(names);
}

export function selectedPlugins(input: string, entries: PluginEntry[], history: { role: string; text: string }[] = []) {
  if (!entries.length) return [];
  const normalize = (text: string) => text.replace(/\s/g, '').toLowerCase();
  const followup = /^(?:请|帮我)?(?:继续|重试|继续实现|继续开发|继续修改|继续优化)[。！!]*$/;
  const prompt = followup.test(input.trim()) ? history.slice().reverse().find(item => item.role === 'user' && !followup.test(item.text.trim()))?.text ?? input : input;
  const request = normalize(prompt.split('\n').filter(line => !line.startsWith('>')).join('\n'));
  const byId = entries.filter(entry => request.includes(`plugin-${entry.draft}/`) || request.includes(`local.generated.${entry.draft}`));
  if (byId.length) return byId;
  const positive = request.split(/[，,。；;]/).filter(part => !/^(?:不要|不需要|别|暂不|无需|不用)/.test(part)).join('，');
  return entries.filter(({name}, index) => {
    const full = normalize(name);
    const short = full.replace(/^(?:本地|我的|智能)/, '');
    const ordinal = `第${'一二三四五六七八'[index]}个`;
    return positive.includes(full) || positive.includes(ordinal) || positive.includes(`第${index + 1}个`) ||
      (short.length >= 2 && positive.includes(short) && entries.filter(entry => normalize(entry.name).includes(short)).length === 1);
  });
}

export function pluginBatch(draft?: string): PluginEntry[] {
  if (!draft) return [];
  const raw = window.localStorage.getItem(`plugin-batch:${draft}`);
  if (!raw) return [];
  const entries: PluginEntry[] = JSON.parse(raw);
  checkedNames(entries.map(entry => entry.name));
  if (entries[0]?.draft !== draft || new Set(entries.map(entry => entry.draft)).size !== entries.length || entries.some(entry => !/^[a-f0-9]{8}-(?:[a-f0-9]{4}-){3}[a-f0-9]{12}$/.test(entry.draft))) throw Error('插件项目关联已损坏');
  return entries;
}

export function pluginForEdit(input: string, history: { role: string; text: string }[], installed: InstalledPackage[]) {
  const text = input.trim();
  if (!text || text.startsWith('/') || /不要|不需要|暂不|先别|如何|怎么|是否|方案|讨论|[?？]|吗$/.test(text)) return;
  const previous = history.slice(-16).filter(message => message.role === 'user').slice(-5).map(message => message.text);
  const continuation = /^(?:请|帮我)?(?:继续|重试|继续实现|继续开发|继续修改)[。！!]*$/.test(text);
  const request = continuation ? previous.at(-1) ?? '' : text;
  if (!/修改|改编|改造|升级|更新|优化|实现|重构|修复|增加|添加/.test(request)) return;
  const matches = installed.filter(item => {
    if (item.source === 'unknown' || (!item.runnable && item.source !== 'project')) return false;
    const name = item.manifest.name;
    if (request.includes(name)) return true;
    const short = name.replace(/^我的/, '');
    return short.length >= 3 && request.includes(short) && previous.some(value => value.includes(name));
  });
  const named = matches.filter(item => request.includes(item.manifest.name));
  const exact = named.filter(item => !named.some(other => other.manifest.name !== item.manifest.name && other.manifest.name.includes(item.manifest.name)));
  if (exact.length) return exact.length === 1 ? exact[0] : undefined;
  return matches.length === 1 ? matches[0] : undefined;
}

export function pluginDraft(storage: Pick<Storage, 'getItem' | 'setItem'>, agent: string, chat: string, project: string, create: boolean | string = false) {
  if (!agent || !chat || chat === 'new' || !project) return;
  const key = `plugin-project:${JSON.stringify([agent, project])}`;
  const existing = storage.getItem(key);
  if (existing && /^[a-f0-9]{8}-(?:[a-f0-9]{4}-){3}[a-f0-9]{12}$/.test(existing)) return existing;
  if (!create) return;
  const id = typeof create === 'string' ? create : crypto.randomUUID();
  if (!/^[a-f0-9]{8}-(?:[a-f0-9]{4}-){3}[a-f0-9]{12}$/.test(id)) return;
  storage.setItem(key, id);
  return id;
}

export function sessionPlugin(agent: string, chat: string, project: string, create: boolean | string = false) {
  try { return pluginDraft(window.localStorage, agent, chat, project, create); }
  catch { return undefined; }
}
