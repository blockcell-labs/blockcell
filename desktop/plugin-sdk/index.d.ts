export type { PluginUI, IconName } from './ui';

export interface PluginManifest {
  id: string;
  name: string;
  version: string;
  apiVersion: 1;
  minAppVersion: string;
  entry: 'main.js';
  styles?: 'styles.css';
  description: string;
  author: string;
  showInSidebar?: boolean;
  iconPath?: string;
  icon?: keyof typeof import('./icons.json').icons;
  iconColor?: keyof typeof import('./icons.json').colors;
  commands?: { id: string; title: string }[];
  storageVersion?: number;
  storageMigrations?: { from: number; rename: { from: string; to: string }[] }[];
  capabilities: ('ui.workspace' | 'storage.private' | 'fs.private' | 'db.sqlite' | 'llm.chat' | 'dialog.file' | 'dialog.confirm' | 'clipboard.read' | 'clipboard.write' | `http.request:${string}` | `mcp.call:${string}:${string}`)[];
  activationEvents: `onView:${string}`[];
}

export interface Disposable {
  dispose(): void;
}

export interface PluginView {
  id: string;
  title: string;
  location: 'workspace';
  mount(container: HTMLElement): void | (() => void);
}

export type McpStatus = 'connected' | 'unconfigured' | 'disabled' | 'connecting' | 'disconnected'
  | 'unauthorized' | 'accessRequired' | 'blocked' | 'invalidEndpoint' | 'missingTool'
  | 'invalidCredentials' | 'gatewayUnavailable' | 'unavailable' | 'timeout' | 'error';

type Scalar = string | number | boolean | null;
type HttpOptions = { query?: Record<string, Scalar>; timeoutMs?: number; secret?: boolean; signal?: AbortSignal };
type ModelOptions = { model?: string; signal?: AbortSignal };
type ChatInput = { messages: {role: 'system' | 'user' | 'assistant'; content: string}[] };
export interface PluginContext {
  readonly ui: import('./ui').PluginUI;
  readonly permissions?: {
    has(capability: string): Promise<boolean>;
    request(capability: string): Promise<boolean>;
  };
  readonly fs?: { readText(path: string): Promise<string | null>; writeText(path: string, text: string): Promise<void>; list(directory?: string): Promise<string[]>; delete(path: string): Promise<void> };
  readonly db?: { open(name: string): {
    query(sql: string, params?: Scalar[]): Promise<Record<string, Scalar>[]>;
    execute(sql: string, params?: Scalar[]): Promise<number>;
    transaction(statements: {sql: string; params?: Scalar[]}[]): Promise<number>;
  } };
  readonly http?: {
    get<T = unknown>(url: string, options?: HttpOptions): Promise<T>;
    post<T = unknown>(url: string, options: HttpOptions & {json: unknown}): Promise<T>;
    download(url: string, options?: HttpOptions): Promise<string>;
  };
  readonly secrets?: { has(domain: string): Promise<boolean>; configure(domain: string): Promise<boolean> };
  readonly llm?: {
    complete(options: ModelOptions & {prompt: string}): Promise<string>;
    chat(options: ModelOptions & ChatInput): Promise<string>;
    stream(options: ModelOptions & (ChatInput | {prompt: string}), onDelta: (delta: string) => void): Promise<string>;
    getStatus(): Promise<'ready' | 'unavailable'>; listModels(): Promise<string[]>;
  };
  readonly dialog?: { confirm(message: string): Promise<boolean>; openFile(): Promise<{name: string; text: string} | null>; saveFile(text: string): Promise<true | null> };
  readonly clipboard?: { readText(): Promise<string>; writeText(text: string): Promise<void> };
  readonly commands: { register(id: string, handler: () => void | Promise<void>): Disposable };
  readonly mcp?: {
    getStatus(server: string): Promise<McpStatus>;
    listTools(server: string): Promise<string[]>;
    requestAccess(server: 'locknote'): Promise<McpStatus>;
    requestAccess(server: string, tool: string): Promise<McpStatus>;
    reconnect(server: string): Promise<McpStatus>;
    openSettings(server: string): Promise<McpStatus>;
    onStatusChange(server: 'locknote', listener: (status: McpStatus) => void): Disposable;
    call(server: 'locknote', tool: 'search_notes', args: { query: string; limit?: number }): Promise<string>;
    call(server: string, tool: string, args: Record<string, unknown>): Promise<unknown>;
  };
  readonly views: { register(view: PluginView): Disposable };
  readonly theme: 'light' | 'dark';
  readonly events: {
    on(event: 'theme:change', listener: (theme: PluginContext['theme']) => void): Disposable;
    on(event: 'visibility:change', listener: (visible: boolean) => void): Disposable;
  };
  readonly storage?: {
    get(key: string): Promise<string | null>;
    set(key: string, value: string): Promise<void>;
    delete(key: string): Promise<void>;
  };
}

export interface PluginModule {
  activate(context: PluginContext): void | Disposable | Promise<void | Disposable>;
  deactivate?(): void | Promise<void>;
}
