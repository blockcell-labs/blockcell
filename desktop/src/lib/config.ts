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

export function effectiveModel(doc: ConfigDocument | null) {
  const pool = configValue(doc, [...defaults, 'modelPool']);
  const entries = Array.isArray(pool) ? pool.flatMap((entry, index) =>
    isNode(entry) && typeof entry.model === 'string' ? [{ index, model: entry.model,
      provider: typeof entry.provider === 'string' ? entry.provider : '',
      priority: Number(entry.priority ?? 1), weight: Number(entry.weight ?? 1) }] : []) : [];
  const primary = entries.sort((left, right) => left.priority - right.priority || right.weight - left.weight)[0];
  return primary ?? { index: -1, model: configString(doc, [...defaults, 'model']), provider: configString(doc, [...defaults, 'provider']) };
}

export function editPrimary(doc: ConfigDocument, field: 'model' | 'provider', value: string): ConfigDocument {
  const { index } = effectiveModel(doc);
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

export function providerProbe(doc: ConfigDocument, saved: ConfigDocument, target = effectiveModel(doc)): ProviderProbe {
  const { model, provider } = target;
  if (!model.trim()) throw new Error('请输入模型名称');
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
  return { provider, model, api_type: protocol, api_base: base, api_key: key,
    proxy: typeof entry.proxy === 'string' ? entry.proxy : undefined };
}

export function modelSaveError(doc: ConfigDocument, saved: ConfigDocument): string {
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
