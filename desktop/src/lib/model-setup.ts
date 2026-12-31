import type { ConfigDocument, ProviderPreset } from './api';
import { configNumber, effectiveModel, keyMask, providerConnection, providerNames, selectModels, withConfigValue } from './config.ts';

const defaults = ['agents', 'defaults'];

export function newModelSetup(doc: ConfigDocument, preset?: ProviderPreset) {
  const stem = preset?.name ?? 'openai-compatible';
  const names = new Set(providerNames(doc));
  let provider = stem;
  for (let suffix = 2; names.has(provider); suffix++) provider = `${stem}-${suffix}`;
  return { provider, apiBase: preset?.apiBase ?? '', apiType: preset?.apiType ?? 'openai',
    apiKey: '', model: '', proxy: '', maxTokens: '', maxContextTokens: '' };
}

type Setup = ReturnType<typeof newModelSetup>;

export function updateSetup(form: Setup, change: Partial<Setup>): Setup {
  const next = { ...form, ...change };
  if (next.apiType !== form.apiType || next.apiBase !== form.apiBase || next.proxy !== form.proxy) next.apiKey = '';
  return next;
}

export function normalizeEndpoint(value: string, apiType: string) {
  const address = value.trim();
  try {
    if (!/^https?:\/\/[^/]/i.test(address) || /[\s\\?#]/.test(address)) throw new Error();
    const url = new URL(address);
    if (url.username || url.password || address.split('/')[2].includes('@')) throw new Error();
    const path = url.pathname.replace(/\/+$/, '');
    const suffix = path.match(/\/(chat\/completions|responses)$/i);
    if (suffix) apiType = suffix[1].toLowerCase() === 'responses' ? 'openai_responses' : 'openai';
    return { apiBase: url.origin + (suffix ? path.slice(0, suffix.index).replace(/\/+$/, '') : path), apiType };
  } catch {
    throw new Error('API 地址须为 HTTP(S)，不能包含账号、空格、查询参数或片段');
  }
}

function prepareProvider(doc: ConfigDocument, saved: ConfigDocument, form: Setup) {
  const provider = form.provider.trim();
  if (!/^[a-zA-Z0-9][a-zA-Z0-9_-]{0,62}$/.test(provider) || ['constructor', 'prototype'].includes(provider)) {
    throw new Error('高级选项中的供应商名称应以字母或数字开头，仅含字母、数字、横线和下划线');
  }
  if (providerNames(doc).includes(provider) || providerNames(saved).includes(provider)) {
    throw new Error('供应商名称已存在，请在高级选项中换一个名称');
  }
  const endpoint = normalizeEndpoint(form.apiBase, form.apiType);
  const proxy = form.proxy.trim();
  if (proxy) {
    try {
      const url = new URL(proxy);
      if (!/^(https?|socks5):\/\/[^/]/i.test(proxy) || /[\s\\?#@]/.test(proxy) || !url.hostname || (url.pathname && url.pathname !== '/')) throw new Error();
    } catch { throw new Error('代理地址须为 HTTP(S) 或 SOCKS5 地址，不含账号、路径或参数'); }
  }
  const apiKey = form.apiKey.trim();
  if (apiKey === keyMask) throw new Error('请填写真实的 API 密钥，不能使用掩码');
  const next = withConfigValue(doc, ['providers', provider], { ...endpoint, apiKey, ...(proxy && { proxy }) });
  return { next, connection: providerConnection(next, saved, provider) };
}

export function setupConnection(doc: ConfigDocument, saved: ConfigDocument, form: Setup) {
  return prepareProvider(doc, saved, form).connection;
}

export function buildModelSetup(doc: ConfigDocument, saved: ConfigDocument, form: Setup) {
  const prepared = prepareProvider(doc, saved, form);
  const { provider } = prepared.connection;
  const model = form.model.trim();
  if (!model) throw new Error('请输入模型 ID，或从模型列表中选择');
  let next = prepared.next;
  for (const field of ['maxContextTokens', 'maxTokens'] as const) {
    const value = form[field].trim();
    if (!value) continue;
    if (!/^\d+$/.test(value) || Number(value) < 1 || Number(value) > 0xffffffff) {
      throw new Error('上下文和输出上限必须是 1 至 4294967295 的整数');
    }
    next = withConfigValue(next, [...defaults, field], Number(value));
  }
  const context = configNumber(next, [...defaults, 'maxContextTokens']);
  if ((form.maxContextTokens || form.maxTokens) && context && configNumber(next, [...defaults, 'maxTokens']) > context) {
    throw new Error('最大输出 Token 不能超过上下文上限');
  }
  if (effectiveModel(doc).index < 0) {
    next = withConfigValue(withConfigValue(next, [...defaults, 'provider'], provider), [...defaults, 'model'], model);
  } else {
    next = selectModels(next, provider, [model]);
  }
  return { next, probe: { ...prepared.connection, model } };
}

export function connectionError(message: string): string {
  if (/\b403\b|forbidden|permission denied/i.test(message)) return '权限不足（403），请确认密钥有权访问此模型';
  if (/\b404\b|model not found|unknown model/i.test(message)) return '未找到模型或接口（404），请核对模型 ID、地址和协议';
  if (/\b429\b|quota|rate limit/i.test(message)) return '请求被限流（429），请检查额度或稍后重试';
  if (/\b401\b|api[_ ]?key|unauthorized|authentication/i.test(message)) return '认证失败（401），请检查 API 密钥';
  if (/timeout|timed out|超时/i.test(message)) return '连接超时，请检查网络和代理';
  return '连接失败，请核对协议、地址和服务运行状态';
}
