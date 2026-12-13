export const apiTypes = ['openai', 'openai_responses', 'anthropic', 'ollama'] as const;
export type ApiType = typeof apiTypes[number];

export interface ProviderPreset {
  name: string;
  apiType: ApiType;
  apiBase: string;
  modelPrefixes: readonly string[];
}

export function isApiType(value: unknown): value is ApiType {
  return apiTypes.some(type => type === value);
}

export function resolveApiType(value: unknown, preset?: ProviderPreset): ApiType {
  const protocol = value === undefined ? (preset ? preset.apiType : apiTypes[0]) : value;
  if (!isApiType(protocol)) throw new Error(`Unsupported apiType: ${String(protocol)}`);
  return protocol;
}

export function newProviderConfig(preset?: ProviderPreset, override?: ApiType) {
  return { apiType: resolveApiType(override, preset), apiBase: preset?.apiBase ?? '', apiKey: '' };
}

export function canTestProvider(protocol: unknown, key?: string, apiBase?: string) {
  if (!isApiType(protocol)) return false;
  if (protocol === 'ollama' || !['', 'dummy', 'ollama'].includes(key?.trim() ?? '')) return true;
  if (!apiBase || (protocol !== 'openai' && protocol !== 'openai_responses')) return false;
  try {
    const url = new URL(apiBase);
    if (url.protocol !== 'http:' && url.protocol !== 'https:') return false;
    return url.hostname === 'localhost' || url.hostname === '[::1]' || /^127(?:\.\d{1,3}){3}$/.test(url.hostname);
  } catch {
    return false;
  }
}
