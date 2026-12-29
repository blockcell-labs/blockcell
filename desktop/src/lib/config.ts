/**
 * 网关 config 文档的读写小工具。
 *
 * 网关的 `GET /v1/config` 返回带 `_revision` 的整份配置，`PUT /v1/config` 也是整份回写，
 * 桌面端只修改内存快照中的目标字段，保留未编辑的配置和读取时的版本。
 *
 * 密钥在读取时被掩码成 `********`，回写时网关会按掩码还原成磁盘上的真值
 * （`blockcell_core::config::restore_masked_secrets`），所以这里不需要特殊处理。
 */
import type { ConfigDocument, ProviderProbe } from './api';

type Node = Record<string, unknown>;

function isNode(value: unknown): value is Node {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

export function configValue(doc: ConfigDocument | null, path: string[]): unknown {
  let node: unknown = doc;
  for (const key of path) {
    if (!isNode(node) || !Object.hasOwn(node, key)) return undefined;
    node = node[key];
  }
  return node;
}

export function configString(doc: ConfigDocument | null, path: string[], fallback = ''): string {
  const value = configValue(doc, path);
  if (typeof value === 'string') return value;
  if (typeof value === 'number') return String(value);
  return fallback;
}

export function configNumber(doc: ConfigDocument | null, path: string[], fallback = 0): number {
  const value = configValue(doc, path);
  return typeof value === 'number' && Number.isFinite(value) ? value : fallback;
}

export function configBool(doc: ConfigDocument | null, path: string[], fallback = false): boolean {
  const value = configValue(doc, path);
  return typeof value === 'boolean' ? value : fallback;
}

const ghostSchedule = ['agents', 'ghost', 'enabled'];
const ghostLearning = ['agents', 'ghost', 'learning'];
const ghostCapture = [...ghostLearning, 'captureEnabled'];
const autoMemory = ['memory', 'memorySystem', 'autoMemoryEnabled'];
const learningSystem = ['memory', 'learningSystem', 'enabled'];
const nudge = ['selfImprove', 'nudge', 'enabled'];
const review = ['selfImprove', 'review', 'enabled'];

function ghostOptions(doc: ConfigDocument | null) {
  const legacy = configBool(doc, [...ghostLearning, 'enabled']);
  const shadow = configBool(doc, [...ghostLearning, 'shadowMode'], true);
  return {
    capture: configBool(doc, ghostCapture, legacy),
    recall: configBool(doc, [...ghostLearning, 'recallEnabled'], legacy && !shadow),
  };
}

export function backgroundSwitches(doc: ConfigDocument | null) {
  const master = configValue(doc, learningSystem);
  return {
    ghost: configBool(doc, ghostSchedule) || (master !== false && ghostOptions(doc).capture),
    memory: configBool(doc, autoMemory),
    learning: master === true && configBool(doc, nudge, true) && configBool(doc, review, true),
  };
}

export function withBackgroundSwitch(
  doc: ConfigDocument,
  name: keyof ReturnType<typeof backgroundSwitches>,
  enabled: boolean,
): ConfigDocument {
  if (name === 'memory') return withConfigValue(doc, autoMemory, enabled);
  const legacyExclusion = configValue(doc, learningSystem) === false;
  if (name === 'ghost') {
    const next = withConfigValue(withConfigValue(doc, ghostSchedule, enabled), ghostCapture, enabled);
    return enabled && legacyExclusion ? withConfigValue(next, learningSystem, null) : next;
  }
  const next = withConfigValue(withConfigValue(doc, nudge, enabled), review, enabled);
  const { capture, recall } = ghostOptions(doc);
  const keepGhost = !legacyExclusion && (capture || recall);
  const updated = withConfigValue(next, learningSystem, !enabled && keepGhost ? null : enabled);
  return enabled && legacyExclusion && capture ? withConfigValue(updated, ghostCapture, false) : updated;
}

/** 返回一份新的文档，只改 path 指向的叶子节点。 */
export function withConfigValue(
  doc: ConfigDocument,
  path: string[],
  value: unknown,
): ConfigDocument {
  if (path.length === 0 || path[0] === '_revision') return doc;
  if (path.some(key => ['__proto__', 'prototype', 'constructor'].includes(key))) return doc;
  const clone = structuredClone(doc);
  let node: Node = clone;
  for (let i = 0; i < path.length - 1; i += 1) {
    const key = path[i];
    if (!isNode(node[key])) node[key] = {};
    node = node[key] as Node;
  }
  node[path[path.length - 1]] = value;
  return clone;
}

export function providerNames(doc: ConfigDocument | null): string[] {
  const providers = configValue(doc, ['providers']);
  return isNode(providers) ? Object.keys(providers) : [];
}

export const protocols = { openai: 'OpenAI Chat', openai_responses: 'OpenAI Responses', anthropic: 'Anthropic', ollama: 'Ollama' };
export const keyMask = '********';
const defaults = ['agents', 'defaults'];

export function effectiveModel(doc: ConfigDocument | null, provider?: string) {
  const pool = configValue(doc, [...defaults, 'modelPool']);
  const entries = Array.isArray(pool) ? pool.flatMap((entry, index) =>
    isNode(entry) && typeof entry.model === 'string' ? [{ index, model: entry.model,
      provider: typeof entry.provider === 'string' ? entry.provider : '',
      priority: Number(entry.priority ?? 1), weight: Number(entry.weight ?? 1) }] : []) : [];
  const primary = entries.sort((left, right) => left.priority - right.priority || right.weight - left.weight)
    .find(entry => provider === undefined || entry.provider === provider);
  if (!primary && entries.length && provider) return { index: -1, provider, model: '' };
  return primary ?? { index: -1, model: configString(doc, [...defaults, 'model']), provider: configString(doc, [...defaults, 'provider']) };
}

export function editPrimary(doc: ConfigDocument, field: 'model' | 'provider', value: string, index = effectiveModel(doc).index): ConfigDocument {
  if (index < 0) return withConfigValue(doc, [...defaults, field], field === 'provider' && !value ? null : value);
  const path = [...defaults, 'modelPool'];
  const pool = configValue(doc, path) as Node[];
  return withConfigValue(doc, path, pool.map((entry, position) => position === index ? { ...entry, [field]: value } : entry));
}

export function maskProviderKeys(doc: ConfigDocument): ConfigDocument {
  const copy = structuredClone(doc);
  for (const name of providerNames(copy)) {
    const entry = configValue(copy, ['providers', name]);
    if (isNode(entry) && entry.apiKey) entry.apiKey = keyMask;
  }
  return copy;
}

export function selectedModels(doc: ConfigDocument, provider: string): string[] {
  const pool = configValue(doc, [...defaults, 'modelPool']);
  const entries = Array.isArray(pool) && pool.length ? pool : [effectiveModel(doc)];
  return [...new Set(entries.flatMap(entry => entry.provider === provider && entry.model?.trim() ? [String(entry.model)] : []))];
}

export function preferModel(doc: ConfigDocument, provider: string, value: string): ConfigDocument {
  const model = value.trim();
  const path = [...defaults, 'modelPool'];
  const original = configValue(doc, path);
  if (!Array.isArray(original) || !original.length) return editPrimary(doc, 'model', model);
  const { index } = effectiveModel(doc, provider);
  if (!model) return index < 0 ? doc : editPrimary(doc, 'model', '', index);
  if (index < 0) return selectModels(doc, provider, [model]);
  const pool = [...original];
  const chosen = pool.findIndex(entry => entry.provider === provider && entry.model === model);
  if (chosen === index) return doc;
  const { priority, weight, ...previous } = pool[index];
  const { priority: nextPriority, weight: nextWeight, ...preferred } = chosen >= 0 ? pool[chosen] : {
    provider, model, priority: Math.min(4294967295, Math.max(...pool.map(entry => entry.priority ?? 1)) + 1), weight: 1,
  };
  pool[index] = { ...preferred, priority, weight };
  pool[chosen < 0 ? pool.length : chosen] = { ...previous, priority: nextPriority, weight: nextWeight };
  return withConfigValue(doc, path, pool);
}

export function selectModels(doc: ConfigDocument, provider: string, models: string[]): ConfigDocument {
  const selected = new Set(models.map(model => model.trim()).filter(Boolean));
  if (!provider || !selected.size) throw new Error('请至少选择一个模型');
  const path = [...defaults, 'modelPool'];
  const original = configValue(doc, path);
  const pool: Node[] = Array.isArray(original) ? original : [];
  const retained = pool.filter(entry => entry.provider !== provider || selected.has(String(entry.model)));
  const existing = new Set(retained.filter(entry => entry.provider === provider).map(entry => entry.model));
  let priority = retained.reduce((highest, entry) => Math.max(highest, Number(entry.priority ?? 1)), 0);
  const primary = effectiveModel(doc);
  let replacing = primary.provider === provider && !selected.has(primary.model) && !existing.size;
  for (const model of selected) {
    if (existing.has(model)) continue;
    const rank = replacing ? Number(pool[primary.index]?.priority ?? 1) : Math.min(priority + 1, 4294967295);
    replacing = false;
    retained.push({ provider, model, priority: rank, weight: 1 });
    priority = Math.max(priority, rank);
  }
  const next = withConfigValue(doc, path, retained);
  if (pool.length) return next;
  return withConfigValue(withConfigValue(next, [...defaults, 'model'], retained[0].model), [...defaults, 'provider'], provider);
}

export function providerProbe(doc: ConfigDocument, saved: ConfigDocument, target = effectiveModel(doc)): ProviderProbe {
  const { model, provider } = target;
  if (!model.trim()) throw new Error('请输入模型名称');
  return { ...providerConnection(doc, saved, provider), model };
}

export function providerConnection(doc: ConfigDocument, saved: ConfigDocument, provider: string): Omit<ProviderProbe, 'model'> {
  if (!provider) throw new Error('请先选择供应商，再测试连接');
  const entry = configValue(doc, ['providers', provider]);
  if (!isNode(entry)) throw new Error('请选择或添加供应商');
  const protocol = String(entry.apiType ?? 'openai');
  if (!Object.hasOwn(protocols, protocol)) throw new Error('请选择支持的接口协议');
  const base = typeof entry.apiBase === 'string' ? entry.apiBase : undefined;
  let local = false;
  if (base !== undefined) {
    try {
      const url = new URL(base);
      if (!['http:', 'https:'].includes(url.protocol) || url.username || url.password || /[?#]/.test(base)) throw new Error();
      local = ['localhost', '[::1]'].includes(url.hostname) || url.hostname.startsWith('127.') && /^127(\.\d+){3}$/.test(url.hostname);
    } catch { throw new Error('接口地址须为 HTTP(S)，不能包含账号、查询参数或片段'); }
  }
  const key = typeof entry.apiKey === 'string' ? entry.apiKey : '';
  const previous = configValue(saved, ['providers', provider]);
  if (key === keyMask && (!isNode(previous) || previous.apiKey !== keyMask ||
      (previous.apiType ?? 'openai') !== protocol || previous.apiBase !== entry.apiBase || previous.proxy !== entry.proxy)) {
    throw new Error('地址、协议或代理已变化，请重新输入密钥或明确清空');
  }
  if (['', 'dummy', 'ollama'].includes(key.trim()) && protocol !== 'ollama' && !(local && protocol.startsWith('openai'))) {
    throw new Error('请输入该供应商的 API 密钥');
  }
  return { provider, api_type: protocol, api_base: base, api_key: key,
    proxy: typeof entry.proxy === 'string' ? entry.proxy : undefined };
}

export function modelSaveError(doc: ConfigDocument, saved: ConfigDocument): string {
  const pool = configValue(doc, [...defaults, 'modelPool']);
  if (Array.isArray(pool) && JSON.stringify(pool) !== JSON.stringify(configValue(saved, [...defaults, 'modelPool']))) {
    const routes = new Set<string>();
    for (const entry of pool) {
      if (!entry.model?.trim()) return `${entry.provider}：请输入模型名称`;
      const route = JSON.stringify([entry.provider, entry.model.trim()]);
      if (routes.has(route)) return `${entry.provider}：模型名称重复`;
      routes.add(route);
    }
  }
  const target = effectiveModel(doc);
  const changed = JSON.stringify(target) !== JSON.stringify(effectiveModel(saved));
  if (changed && !target.model.trim()) return '请输入模型名称';
  if (changed && target.provider && !providerNames(doc).includes(target.provider)) return '请先配置所选供应商';
  for (const name of providerNames(doc)) {
    const path = ['providers', name];
    if (JSON.stringify(configValue(doc, path)) === JSON.stringify(configValue(saved, path)) && !(changed && name === target.provider)) continue;
    try { providerProbe(doc, saved, { ...target, provider: name }); }
    catch (error) { return `${name}：${(error as Error).message}`; }
  }
  return '';
}
