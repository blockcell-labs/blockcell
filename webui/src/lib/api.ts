import { clearAuthToken, getAuthToken } from './auth';
import { authenticatedFileEndpoint } from './authenticated-file';
import type { ApiType, ProviderPreset } from './provider';
import { pluginUpdate, type PluginConfig, type PluginSelection } from './plugin-selection';

declare global {
  interface Window {
    BLOCKCELL_API_BASE?: string;
  }
}

export const API_BASE =
  (typeof window !== 'undefined' && window.BLOCKCELL_API_BASE) || import.meta.env.VITE_API_BASE || 'http://localhost:18790';


function buildQuery(params?: Record<string, string | number | undefined | null>) {
  const qs = new URLSearchParams();
  for (const [key, value] of Object.entries(params || {})) {
    if (value !== undefined && value !== null && value !== '') {
      qs.set(key, String(value));
    }
  }
  const suffix = qs.toString();
  return suffix ? `?${suffix}` : '';
}

async function fetchWithTimeout(input: RequestInfo | URL, init: RequestInit = {}, timeoutMs = 8000): Promise<Response> {
  const controller = new AbortController();
  const timer = window.setTimeout(() => controller.abort(), timeoutMs);

  try {
    return await fetch(input, {
      ...init,
      signal: controller.signal,
    });
  } catch (error) {
    if (error instanceof DOMException && error.name === 'AbortError') {
      throw new Error(`Request timed out after ${Math.ceil(timeoutMs / 1000)}s`);
    }
    throw error;
  } finally {
    window.clearTimeout(timer);
  }
}

async function request<T>(path: string, options?: RequestInit): Promise<T> {
  const url = `${API_BASE}/v1${path}`;
  const token = getAuthToken();
  const headers: Record<string, string> = {
    'Content-Type': 'application/json',
    ...(options?.headers as Record<string, string>),
  };
  if (token) {
    headers['Authorization'] = `Bearer ${token}`;
  }
  const res = await fetchWithTimeout(url, { ...options, headers });
  if (!res.ok) {
    const text = await res.text();
    throw new Error(`API ${res.status}: ${text}`);
  }
  return res.json();
}

function ensureStatusOk<T extends { status?: string; message?: string }>(result: T): T {
  if (result?.status === 'error') {
    throw new Error(result.message || 'Request failed');
  }
  return result;
}

// Auth
export async function login(password: string): Promise<{ token?: string; error?: string }> {
  const url = `${API_BASE}/v1/auth/login`;
  const res = await fetchWithTimeout(url, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ password }),
  });
  return res.json();
}

export function logout() {
  clearAuthToken();
  window.location.reload();
}

// P0: Chat
export function sendChat(content: string, chatId?: string, media: string[] = [], agentId?: string) {
  return request<{ status: string; message: string; session_id: string }>('/chat', {
    method: 'POST',
    body: JSON.stringify({ content, chat_id: chatId, channel: 'ws', media, agent_id: agentId }),
  });
}

// P0: Health
export function getHealth() {
  return request<{ status: string; model: string; uptime_secs: number; version: string }>('/health');
}

// P0: Tasks
export function getTasks(agentId?: string) {
  return request<{ queued: number; running: number; completed: number; failed: number; tasks: any[] }>(`/tasks${buildQuery({ agent: agentId })}`);
}

// P0: Sessions
export function getSessions(agentId?: string) {
  return request<{ sessions: SessionInfo[]; next_cursor: number | null; total: number }>(`/sessions${buildQuery({ agent: agentId })}`);
}

export function getSessionsPage(params?: { limit?: number; cursor?: number; agent?: string }) {
  return request<{ sessions: SessionInfo[]; next_cursor: number | null; total: number }>(`/sessions${buildQuery({ limit: params?.limit, cursor: params?.cursor, agent: params?.agent })}`);
}

export function getSession(id: string, agentId?: string) {
  return request<{ session_id: string; messages: ChatMsg[] }>(`/sessions/${id}${buildQuery({ agent: agentId })}`)
    .catch((error: Error) => {
      if (error.message.startsWith('API 404:')) {
        return { session_id: id, messages: [] };
      }
      throw error;
    });
}

export function deleteSession(id: string, agentId?: string) {
  return request<{ status: string }>(`/sessions/${id}${buildQuery({ agent: agentId })}`, { method: 'DELETE' });
}

export function renameSession(id: string, name: string, agentId?: string) {
  return request<{ status: string }>(`/sessions/${id}/rename${buildQuery({ agent: agentId })}`, {
    method: 'PUT',
    body: JSON.stringify({ name }),
  });
}

// P1: Config
export function getConfig() {
  return request<any>('/config');
}

export function getPluginConfig() {
  return request<PluginConfig & { status?: string; message?: string }>('/config/plugins').then(ensureStatusOk);
}

export function updatePluginConfig(previous: PluginSelection, selection: PluginSelection) {
  return request<{ status: 'ok' | 'error'; message: string }>('/config/plugins', {
    method: 'PUT',
    body: JSON.stringify(pluginUpdate(previous, selection)),
  }).then(ensureStatusOk);
}

type ConfigPatch =
  | { domain: 'network'; previous: unknown; value: { proxy?: string; noProxy?: string[] } }
  | { domain: 'models'; revision: string; providers: Record<string, unknown>; modelPool: unknown[]; model?: string; provider?: string };

export function patchConfig(patch: ConfigPatch) {
  return request<{ status: string; message: string; revision: string; network?: unknown }>('/config', {
    method: 'PATCH',
    body: JSON.stringify(patch),
  }).then(ensureStatusOk);
}

export function getConfigRaw() {
  return request<{ status: string; content: string; path: string; revision: string }>('/config/raw').then(ensureStatusOk);
}

export function updateConfigRaw(content: string, revision: string) {
  return request<{ status: string; message: string; revision: string }>('/config/raw', {
    method: 'PUT',
    body: JSON.stringify({ content, revision }),
  }).then(ensureStatusOk);
}

export function getProviderPresets() {
  return request<ProviderPreset[]>('/config/provider-presets');
}

export function testProvider(params: { model?: string; api_key?: string; api_base?: string; api_type?: ApiType; proxy?: string; content?: string; provider?: string }) {
  return request<{ status: string; message: string }>('/config/test-provider', {
    method: 'POST',
    body: JSON.stringify(params),
  }).then(ensureStatusOk);
}

export function reloadConfig() {
  return request<{ status: string; message: string }>('/config/reload', {
    method: 'POST',
  }).then(ensureStatusOk);
}

// P1: Memory
export function getMemories(params?: { q?: string; scope?: string; type?: string; limit?: number; agent?: string }) {
  return request<any>(`/memory${buildQuery({ q: params?.q, scope: params?.scope, type: params?.type, limit: params?.limit, agent: params?.agent })}`);
}

export function createMemory(data: any, agentId?: string) {
  return request<any>(`/memory${buildQuery({ agent: agentId })}`, { method: 'POST', body: JSON.stringify(data) });
}

export function deleteMemory(id: string, agentId?: string) {
  return request<any>(`/memory/${id}${buildQuery({ agent: agentId })}`, { method: 'DELETE' });
}

export function getMemoryStats(agentId?: string) {
  return request<any>(`/memory/stats${buildQuery({ agent: agentId })}`);
}

// P1: Tools / Skills / Evolution / Stats
export function getTools() {
  return request<{ tools: any[]; count: number }>('/tools');
}

export function getSkills() {
  return request<{ skills: any[]; count: number }>('/skills');
}

export function searchSkills(query: string) {
  return request<{ results: any[]; count: number; query: string }>('/skills/search', {
    method: 'POST',
    body: JSON.stringify({ query }),
  });
}

export function getEvolution() {
  return request<{ records: any[]; count: number }>('/evolution');
}

export function getEvolutionDetail(id: string) {
  return request<{ record: EvolutionRecord; kind: string }>(`/evolution/${id}`);
}

export function getEvolutionToolEvolutions() {
  return request<{ records: CoreEvolutionRecord[]; count: number }>('/evolution/tool-evolutions');
}

export function triggerEvolution(skillName: string, description: string) {
  return request<{ status: string; evolution_id?: string; error?: string }>('/evolution/trigger', {
    method: 'POST',
    body: JSON.stringify({ skill_name: skillName, description }),
  });
}

export function deleteEvolution(id: string) {
  return request<{ status: string }>(`/evolution/${id}`, { method: 'DELETE' });
}

export function stopEvolution(id: string) {
  return request<{ status: string; message?: string }>(`/evolution/${id}/stop`, { method: 'POST' });
}

export function resumeEvolution(id: string) {
  return request<{ status: string; message?: string }>(`/evolution/${id}/resume`, { method: 'POST' });
}

export function testSkill(skillName: string, input: string) {
  return request<{ status: string; skill_name: string; result?: string; error?: string; duration_ms?: number }>('/evolution/test', {
    method: 'POST',
    body: JSON.stringify({ skill_name: skillName, input }),
  });
}

export function getTestSuggestion(skillName: string) {
  return request<{ skill_name: string; suggestion?: string; error?: string }>('/evolution/test-suggest', {
    method: 'POST',
    body: JSON.stringify({ skill_name: skillName }),
  });
}

export function getSkillVersions(skillName: string) {
  return request<{ versions: any[]; current_version: string }>(`/evolution/versions/${skillName}`);
}

export function getToolEvolutionVersions(toolId: string) {
  return request<{ capability_id: string; versions: any[]; current_version: string }>(`/evolution/tool-versions/${toolId}`);
}

export function getEvolutionSummary() {
  return request<EvolutionSummary>('/evolution/summary');
}

export function getStats() {
  return request<any>('/stats');
}

// P1: Cron
export function getCronJobs(agentId?: string) {
  return request<{ jobs: any[]; count: number }>(`/cron${buildQuery({ agent: agentId })}`);
}

export function createCronJob(data: any, agentId?: string) {
  return request<any>(`/cron${buildQuery({ agent: agentId })}`, { method: 'POST', body: JSON.stringify(data) });
}

export function deleteCronJob(id: string, agentId?: string) {
  return request<any>(`/cron/${id}${buildQuery({ agent: agentId })}`, { method: 'DELETE' });
}

export function runCronJob(id: string, agentId?: string) {
  return request<any>(`/cron/${id}/run${buildQuery({ agent: agentId })}`, { method: 'POST' });
}

// P2: Alerts
export function getAlerts() {
  return request<{ rules: AlertRule[]; count: number }>('/alerts');
}

export function createAlert(data: Partial<AlertRule>) {
  return request<{ status: string; rule_id: string }>('/alerts', {
    method: 'POST',
    body: JSON.stringify(data),
  });
}

export function updateAlert(id: string, data: Partial<AlertRule>) {
  return request<{ status: string }>(`/alerts/${id}`, {
    method: 'PUT',
    body: JSON.stringify(data),
  });
}

export function deleteAlert(id: string) {
  return request<{ status: string }>(`/alerts/${id}`, { method: 'DELETE' });
}

export function getAlertHistory() {
  return request<{ history: AlertHistoryEntry[] }>('/alerts/history');
}

// P2: Streams
export function getStreams() {
  return request<{ streams: StreamInfo[]; count: number }>('/streams');
}

export function getStreamData(id: string, limit = 50) {
  return request<any>(`/streams/${id}/data?limit=${limit}`);
}

// Toggles
export function getToggles() {
  return request<{ skills: Record<string, boolean>; tools: Record<string, boolean> }>('/toggles');
}

export function updateToggle(category: 'skills' | 'tools', name: string, enabled: boolean) {
  return request<{ status: string; category: string; name: string; enabled: boolean }>('/toggles', {
    method: 'PUT',
    body: JSON.stringify({ category, name, enabled }),
  });
}

// P2: Files
export function getFiles(path = '.', agentId?: string) {
  return request<{ path: string; entries: FileEntry[]; count: number }>(`/files${buildQuery({ path, agent: agentId })}`);
}

export function getFileContent(path: string, agentId?: string) {
  return request<FileContent>(`/files/content${buildQuery({ path, agent: agentId })}`);
}

async function fetchFileBlob(path: string, agentId: string | undefined, inline: boolean): Promise<Blob> {
  const token = getAuthToken();
  const headers: Record<string, string> = {};
  if (token) headers.Authorization = `Bearer ${token}`;
  const response = await fetchWithTimeout(
    authenticatedFileEndpoint(API_BASE, path, agentId, inline),
    { headers },
  );
  if (!response.ok) throw new Error(`API ${response.status}: ${await response.text()}`);
  return response.blob();
}

export function getMediaFileBlob(path: string, agentId?: string) {
  return fetchFileBlob(path, agentId, true);
}

export async function downloadFile(path: string, filename: string, agentId?: string) {
  const blob = await fetchFileBlob(path, agentId, false);
  const url = URL.createObjectURL(blob);
  try {
    const anchor = document.createElement('a');
    anchor.href = url;
    anchor.download = filename;
    anchor.click();
  } finally {
    window.setTimeout(() => URL.revokeObjectURL(url), 0);
  }
}

export function uploadFile(path: string, content: string, encoding: 'utf-8' | 'base64' = 'utf-8', agentId?: string) {
  return request<{ status: string; path: string }>(`/files/upload${buildQuery({ agent: agentId })}`, {
    method: 'POST',
    body: JSON.stringify({ path, content, encoding }),
  });
}

// Evolution types
export interface EvolutionSummary {
  skill_evolution: { total: number; active: number; completed: number; failed: number };
  tool_evolution: { total: number; active: number; completed: number; failed: number };
  inventory: { user_skills: number; builtin_skills: number; registered_tools: number };
}

export interface EvolutionRecord {
  id: string;
  skill_name: string;
  context: {
    skill_name: string;
    current_version: string;
    trigger: any;
    error_stack?: string;
    source_snippet?: string;
    tool_schemas: any[];
    timestamp: number;
  };
  patch?: {
    diff: string;
    explanation: string;
    generated_at: number;
  };
  audit?: {
    passed: boolean;
    issues: { severity: string; category: string; message: string }[];
    audited_at: number;
  };
  shadow_test?: {
    passed: boolean;
    test_cases_run: number;
    test_cases_passed: number;
    errors: string[];
    tested_at: number;
  };
  rollout?: {
    stages: { percentage: number; duration_minutes: number; error_threshold: number }[];
    current_stage: number;
    started_at: number;
  };
  status: string;
  attempt: number;
  feedback_history: {
    attempt: number;
    stage: string;
    feedback: string;
    previous_code: string;
    timestamp: number;
  }[];
  created_at: number;
  updated_at: number;
}

export interface CoreEvolutionRecord {
  id: string;
  capability_id: string;
  description: string;
  status: string;
  provider_kind: string;
  source_code?: string;
  artifact_path?: string;
  compile_output?: string;
  validation?: {
    passed: boolean;
    checks: { name: string; passed: boolean; message: string }[];
  };
  attempt: number;
  feedback_history: {
    attempt: number;
    stage: string;
    feedback: string;
    previous_code: string;
    timestamp: number;
  }[];
  input_schema?: any;
  output_schema?: any;
  created_at: number;
  updated_at: number;
}

// Types
export interface AlertRule {
  id: string;
  name: string;
  enabled: boolean;
  source: any;
  metric_path: string;
  operator: string;
  threshold: number;
  threshold2?: number;
  cooldown_secs: number;
  check_interval_secs: number;
  notify: { channel: string; template?: string; params?: any };
  on_trigger: any[];
  state: {
    last_value?: number;
    prev_value?: number;
    last_check_at?: number;
    last_triggered_at?: number;
    trigger_count: number;
    last_error?: string;
  };
  created_at: number;
  updated_at: number;
}

export interface AlertHistoryEntry {
  rule_id: string;
  name: string;
  trigger_count: number;
  last_triggered_at?: number;
  last_value?: number;
  threshold?: number;
  operator?: string;
}

export interface StreamInfo {
  stream_id: string;
  url: string;
  protocol: string;
  status: string;
  message_count: number;
  buffered: number;
  created_at: number;
  last_message_at?: number;
  error?: string;
  auto_restore: boolean;
  reconnect_count: number;
}

export interface FileEntry {
  name: string;
  path: string;
  is_dir: boolean;
  size: number;
  type: string;
  modified?: string;
}

export interface FileContent {
  path: string;
  encoding: string;
  mime_type: string;
  size: number;
  content: string;
}

// Pool status
export interface PoolEntry {
  model: string;
  provider: string;
  weight: number;
  priority: number;
  toolCallMode?: 'native' | 'text' | 'none' | 'auto';
}

export interface PoolStatus {
  using_pool: boolean;
  entries: PoolEntry[];
  evolution_model?: string;
  evolution_provider?: string;
}

export function getPoolStatus() {
  return request<PoolStatus>('/pool/status');
}

// Persona files
export interface PersonaFile {
  name: string;
  exists: boolean;
  content: string;
  size: number;
}

export function getPersonaFiles() {
  return request<{ files: PersonaFile[] }>('/persona/files');
}

export function getPersonaFile(name: string) {
  return request<{ name: string; content: string; exists: boolean }>(`/persona/file?name=${encodeURIComponent(name)}`);
}

export function savePersonaFile(name: string, content: string) {
  return request<{ status: string; name: string; size: number }>('/persona/file', {
    method: 'PUT',
    body: JSON.stringify({ name, content }),
  });
}

// Ghost Agent
export interface GhostConfig {
  enabled: boolean;
  model: string | null;
  schedule: string;
  maxSyncsPerDay: number;
  autoSocial: boolean;
}

export interface GhostActivity {
  session_id: string;
  timestamp: string;
  message_count: number;
  routine_prompt: string;
  summary: string;
  tool_calls: string[];
}

export interface GhostModelOptions {
  providers: string[];
  default_model: string;
}

export function getGhostConfig() {
  return request<GhostConfig>('/ghost/config');
}

export function updateGhostConfig(config: Partial<GhostConfig>) {
  return request<{ status: string; message: string; config?: GhostConfig }>('/ghost/config', {
    method: 'PUT',
    body: JSON.stringify(config),
  });
}

export function getGhostActivity(limit = 20) {
  return request<{ activities: GhostActivity[]; count: number }>(`/ghost/activity?limit=${limit}`);
}

export function getGhostModelOptions() {
  return request<GhostModelOptions>('/ghost/model-options');
}

// Channels
export interface ChannelFieldSpec {
  key: string;
  label: string;
  secret: boolean;
  kind: 'text' | 'number' | 'list' | 'optional';
}

export interface ChannelField extends ChannelFieldSpec {
  value: string;
}

export interface ChannelInfo {
  id: string;
  pluginId: string;
  compiled: boolean;
  selected: boolean;
  health: { state: string; running: number; planned: number };
  name: string;
  icon: string;
  doc: string;
  configured: boolean;
  enabled: boolean;
  ownerAgent?: string;
  accountOwners?: Record<string, string>;
  defaultAccountId?: string;
  accounts?: string[];
  accountFields: ChannelFieldSpec[];
  accountValues: Record<string, Record<string, string | boolean>>;
  listeners?: string[];
  listenerCount?: number;
  fields: ChannelField[];
}

export interface ChannelRuntimeStatus {
  name: string;
  active: boolean;
  detail: string;
}

export function getChannels() {
  return request<{ channels: ChannelInfo[]; agentIds: string[] }>('/channels');
}

export function getChannelsStatus() {
  return request<{ channels: ChannelRuntimeStatus[] }>('/channels/status');
}

export function updateChannel(id: string, fields: Record<string, string>, enabled?: boolean) {
  return request<{ status: string; channel: string }>(`/channels/${id}`, {
    method: 'PUT',
    body: JSON.stringify({ fields, enabled }),
  });
}

export function updateChannelConfig(id: string, data: {
  fields: Record<string, string>;
  enabled: boolean;
  accounts: Record<string, any>;
  defaultAccountId: string;
  ownerAgent?: string;
  accountOwners: Record<string, string>;
}) {
  return request<{ status: string; channel: string; message?: string }>(`/channels/${id}/config`, {
    method: 'PUT',
    body: JSON.stringify(data),
  });
}

export function setChannelOwner(channel: string, agent: string) {
  return request<{ status: string; channel: string; agent: string }>(`/channel-owners/${channel}`, {
    method: 'PUT',
    body: JSON.stringify({ agent }),
  });
}

export function clearChannelOwner(channel: string) {
  return request<{ status: string; channel: string }>(`/channel-owners/${channel}`, {
    method: 'DELETE',
  });
}

export function setChannelAccountOwner(channel: string, accountId: string, agent: string) {
  return request<{ status: string; channel: string; accountId: string; agent: string }>(
    `/channel-owners/${channel}/accounts/${encodeURIComponent(accountId)}`,
    {
      method: 'PUT',
      body: JSON.stringify({ agent }),
    }
  );
}

export function clearChannelAccountOwner(channel: string, accountId: string) {
  return request<{ status: string; channel: string; accountId: string }>(
    `/channel-owners/${channel}/accounts/${encodeURIComponent(accountId)}`,
    {
      method: 'DELETE',
    }
  );
}

// Hub (community skills)
export function getHubSkills() {
  return request<any>('/hub/skills');
}

export function installHubSkill(name: string) {
  return request<{ status: string; skill: string; size_bytes?: number }>(`/hub/skills/${encodeURIComponent(name)}/install`, {
    method: 'POST',
  });
}

// Skills management
export function deleteSkill(name: string) {
  return request<{ status: string; skill: string }>(`/skills/${encodeURIComponent(name)}`, {
    method: 'DELETE',
  });
}

export function installExternalSkill(url: string) {
  return request<{
    status: string;
    skill: string;
    message: string;
    evolution_id?: string;
    files_downloaded?: number;
    size_bytes?: number;
    skill_dir?: string;
  }>('/skills/install-external', {
    method: 'POST',
    body: JSON.stringify({ url }),
  });
}

export interface SessionInfo {
  id: string;
  channel?: string;
  chat_id?: string;
  account_id?: string;
  agent_id?: string;
  legacy_id?: string;
  name: string;
  updated_at: string;
  message_count: number;
}

export interface ChatMsg {
  role: string;
  content: any;
  tool_calls?: any[];
  tool_call_id?: string;
  reasoning_content?: string;
}
