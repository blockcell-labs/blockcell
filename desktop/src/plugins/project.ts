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

export type PluginEntry = { name: string; draft: string };
export type PluginSpec = { name: string; description: string; features: string[]; acceptance: string[]; capabilities: string[] };
export type PluginProposal = { action: 'create'; plugins: PluginSpec[] } | { action: 'open'; name: string } | { action: 'list' } | { action: 'invalid' };
export type PluginDelivery = { draft: string; prompt?: string; creation?: { plugins: PluginSpec[]; batch: PluginEntry[] } };

export function manualPlugin(name = ''): PluginSpec {
  return { name, description: '', features: [], acceptance: [], capabilities: [] };
}

export function checkedNames(names: unknown): string[] {
  if (!Array.isArray(names) || !names.length || names.length > 8 || names.some(name => typeof name !== 'string' || !name.trim() || name.length > 40 || /[\p{Cc}\p{Cf}\\/:|]/u.test(name))) {
    throw Error('请列出 1–8 个插件名称，每个名称不超过 40 个字符');
  }
  const normalized = names.map(name => name.trim());
  if (new Set(normalized.map(name => name.replace(/\s/g, '').toLowerCase())).size !== names.length) throw Error('插件名称重复，请分别命名');
  return normalized;
}

function suggestedCapability(value: string) {
  return ['ui.workspace', 'storage.private', 'fs.private', 'db.sqlite', 'llm.chat', 'dialog.file', 'dialog.confirm', 'clipboard.read', 'clipboard.write'].includes(value) ||
    /^http\.request:(?:[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z]{2,63}$/.test(value) ||
    /^mcp\.call:[a-zA-Z0-9_.-]+:[a-zA-Z0-9_.-]+$/.test(value);
}

function checkedSpecs(plugins: unknown): PluginSpec[] {
  const invalid = Error('模型返回的插件清单格式不正确');
  const text = (value: unknown) => {
    if (typeof value !== 'string' || !value.trim() || value.length > 240 || /[\p{Cc}\p{Cf}]/u.test(value)) throw invalid;
    return value.trim();
  };
  const list = (values: unknown, limit: number, optional = false) => {
    if (!Array.isArray(values) || (!optional && !values.length) || values.length > limit) throw invalid;
    return values.map(text);
  };
  if (!Array.isArray(plugins)) throw invalid;
  const names = checkedNames(plugins.map(item => item?.name));
  return plugins.map((item, index) => {
    if (Object.keys(item).some(key => !['name', 'description', 'features', 'acceptance', 'capabilities'].includes(key))) throw invalid;
    const capabilities = list(item.capabilities, 16, true);
    if (!capabilities.every(suggestedCapability)) throw invalid;
    return { name: names[index], description: text(item.description), features: list(item.features, 12), acceptance: list(item.acceptance, 8), capabilities };
  });
}

export function readPluginProposal(value: unknown): PluginProposal | undefined {
  try {
    const result = typeof value === 'string' ? JSON.parse(value) : value;
    if (result?.status !== 'awaiting_desktop_confirmation') return;
    if (result.proposal === 'list') return { action: 'list' };
    if (result.plugins !== undefined) {
      if (result.proposal !== 'create' || result.names !== undefined) return { action: 'invalid' };
      return { action: 'create', plugins: checkedSpecs(result.plugins) };
    }
    const names = checkedNames(result.names);
    if (result.proposal === 'open' && names.length === 1) return { action: 'open', name: names[0] };
    if (result.proposal === 'create') return { action: 'create', plugins: names.map(name => manualPlugin(name)) };
  } catch { return { action: 'invalid' }; }
  return { action: 'invalid' };
}

export function mergePlugins(plugins: PluginSpec[]): PluginSpec {
  const values = (field: 'features' | 'acceptance' | 'capabilities') => [...new Set(plugins.flatMap(item => item[field]))];
  return { name: plugins[0].name, description: plugins.map(item => item.description).filter(Boolean).join('；'),
    features: values('features'), acceptance: values('acceptance'), capabilities: values('capabilities') };
}

export function targetsForTurn(batch: PluginEntry[], prompt: string, history: { role: string; text: string }[], confirmed?: PluginEntry[]) {
  if (confirmed) {
    if (confirmed.length !== batch.length || confirmed.some((item, index) => item.name !== batch[index].name || item.draft !== batch[index].draft)) {
      throw Error('插件目录与确认清单不一致，已停止发送');
    }
    return confirmed;
  }
  const selected = selectedPlugins(prompt, batch, history);
  return selected.length ? selected : batch;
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
