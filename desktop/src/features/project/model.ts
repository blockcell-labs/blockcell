import type { Location, Suggestion } from './assistant';
import { ReviewState } from './review/model.ts';
import type { SearchFilters, SearchKind, SearchResults } from './search';

export interface ProjectInfo { id: string; name: string; trusted: boolean; temporaryTrust?: boolean; recentId?: string; watching?: boolean; pluginOnly?: boolean }
export interface Tab { language?: string; path: string; base: string; text: string; saving?: boolean; media?: boolean; conflict?: boolean; cursor?: number }
export interface Change { path: string; code: string }
export interface Status { branch: string; files: Change[] }
export interface Entry { name: string; folder: boolean }
export interface ProjectJump { line: number; column?: number; length?: number; preview?: boolean }
export function tabLabel(tabs: Tab[], tab: Tab) {
  const parts = tab.path.split('/');
  const name = parts.pop()!;
  return parts.length && tabs.some(other => other !== tab && other.path.split('/').pop() === name) ? `${name} · ${parts.join('/')}` : name;
}

export function branchLabel(branch: string) {
  const ahead = branch.match(/ahead (\d+)/)?.[1];
  const behind = branch.match(/behind (\d+)/)?.[1];
  return branch.split('...')[0] + (ahead ? ` ↑${ahead}` : '') + (behind ? ` ↓${behind}` : '');
}

export function gitBadge(code: string) {
  return isConflict(code) ? '!' : code === '??' ? 'U' : code.trim().at(-1);
}

function folderBadges(files: Change[]) {
  const badges = new Map<string, string>();
  for (const { path, code } of files) {
    const badge = gitBadge(code);
    const marker = badge === '!' ? '!' : badge === 'A' || badge === 'U' ? 'A' : 'M';
    for (let end = path.lastIndexOf('/'); end > 0; end = path.lastIndexOf('/', end - 1)) {
      const folder = path.slice(0, end);
      const current = badges.get(folder);
      if (current === '!' || current === marker || (current === 'M' && marker === 'A')) break;
      badges.set(folder, marker);
    }
  }
  return badges;
}
export interface ConsoleState { running: boolean; session: string; bytes: string; end: number }
export function changedText(line: string, other: string) {
  const left = Array.from(line), right = Array.from(other);
  const limit = Math.min(left.length, right.length);
  let start = 0, end = 0;
  while (start < limit && left[start] === right[start]) start++;
  while (start + end < limit && left[left.length - end - 1] === right[right.length - end - 1]) end++;
  return [left.slice(0, start).join(''), left.slice(start, left.length - end).join(''), left.slice(left.length - end).join('')];
}

export function splitPatch(text: string) {
  const rows: { header?: string; left?: string; right?: string }[] = [];
  let removed: string[] = [], added: string[] = [];
  let hunk = false;
  function flush() {
    for (let index = 0; index < Math.max(removed.length, added.length); index++) {
      rows.push({ left: removed[index] ?? '', right: added[index] ?? '' });
    }
    removed = []; added = [];
  }
  for (const line of text.split('\n')) {
    if (line.startsWith('diff --git ')) hunk = false;
    if (hunk && line.startsWith('-')) removed.push(line);
    else if (hunk && line.startsWith('+')) added.push(line);
    else {
      flush();
      if (line.startsWith('@@')) hunk = true;
      if (hunk && line.startsWith(' ')) rows.push({ left: line, right: line });
      else if (line) rows.push({ header: line });
    }
  }
  flush();
  return rows;
}

export function isConflict(code = '') { return ['DD','AU','UD','UA','DU','AA','UU'].includes(code); }

export function gitGroups(changes: Change[]) {
  const files = changes.filter(file => !isConflict(file.code));
  return [
    { type: 'staged', label: '已暂存', files: files.filter(file => ![' ', '?'].includes(file.code[0])) },
    { type: 'working', label: '未暂存', files: files.filter(file => ![' ', '?'].includes(file.code[1])) },
    { type: 'new', label: '未跟踪', files: files.filter(file => file.code === '??') },
  ];
}

export function reference(path: string, line: number, text: string) {
  if (/(^|\/)(\.env(?:\.|$)|\.(?:ssh|aws|gnupg)\/|\.(?:npmrc|netrc)$|id_(rsa|ed25519|ecdsa|dsa)|credentials(?:\.|$))|\.(key|pem|p12|pfx|jks)$/i.test(path)) throw Error('请勿引用敏感文件');
  if (text.length > 12000) throw Error('请选取不超过 12000 字的代码段');
  const fence = '`'.repeat(Math.max(3, ...Array.from(text.matchAll(/`+/g), match => match[0].length + 1)));
  return `项目代码 ${path}:${line}\n${fence}\n${text}\n${fence}`;
}

interface ProjectChat {
  snippets: { label: string; content: string; length: number }[];
  suggestion?: Suggestion & { tab: Tab; path: string };
}

export class Project {
  review = new ReviewState(this);
  revealChat?: () => void;
  private chats = new WeakMap<object, ProjectChat>();
  private chat: ProjectChat = { snippets: [] };
  useChat(scope: object) {
    this.chat = this.chats.get(scope) ?? { snippets: [] };
    this.chats.set(scope, this.chat);
    if (this.suggestion && !this.tabs.includes(this.suggestion.tab)) this.suggestion = undefined;
  }
  get snippets() { return this.chat.snippets; }
  set snippets(items: ProjectChat['snippets']) { this.chat.snippets = items; }
  get suggestion() { return this.chat.suggestion; }
  set suggestion(value: ProjectChat['suggestion']) { this.chat.suggestion = value; }
  quote(path: string, line: number, text: string) {
    const content = reference(path, line, text);
    if (this.snippets.some(item => item.content === content)) return this.revealChat?.();
    if (this.snippets.length >= 8 || this.snippets.reduce((size, item) => size + item.length, text.length) > 12000) throw Error('最多引用 8 段代码，合计不超过 12000 字');
    const end = line + text.replace(/\n$/, '').split('\n').length - 1;
    this.snippets.push({ label: `${path}:${line}${end > line ? `-${end}` : ''}`, content, length: text.length });
    this.revealChat?.();
    this.update();
  }
  gitView: 'changes' | 'history' | 'manage' = 'changes';
  historyPath = '';
  navigation: 'files' | 'search' | 'git' = 'files';
  navHidden = false;
  diffs: { title: string; text: string; action: string; path: string; base?: string }[] = [];
  activeDiff = '';
  preferences = { font: 13, wrap: false, spaces: false, indent: 2 };
  configure(values: Partial<Project['preferences']>) {
    this.preferences = { ...this.preferences, ...values };
    this.persistFiles();
  }
  diagnostics = new WeakMap<Tab, Location[]>();
  command?: 'search' | 'content' | 'symbols' | 'terminal' | 'git';
  search = {
    kind: 'names' as SearchKind, terms: { names: '', content: '', symbols: '' },
    regex: false, sensitive: false, whole: false, filtersOpen: false,
    directory: '', include: '', exclude: '', collapsed: new Set<string>(),
    cache: new Map<SearchKind, { key: string; results: SearchResults }>(),
  };
  locationRequest?: ProjectJump & { path: string; reference?: 'name' | 'path'; diff?: 'working' | 'staged' | 'new_diff' };
  rules = '';
  todos: { title: string; done: boolean }[] = [];
  info: ProjectInfo;
  root?: string;
  favorites: string[] = [];
  recentFiles: string[] = [];
  contextFiles: string[] = [];
  private storage?: Pick<Storage, 'getItem' | 'setItem'>;
  private get filesKey() { return `blockcell.project.files.${this.info.recentId}`; }
  tabs: Tab[] = [];
  pinned = new Set<string>();
  split = '';
  layout?: { paths: string[]; active: string; split: string; pinned: string[]; expanded: string[]; cursors?: Record<string, number> };
  active = '';
  expanded = new Set<string>();
  status: Status | null = null;
  codes = new Map<string, string>();
  folderBadges = new Map<string, string>();
  gitError = '';
  busy = false;
  running = false;
  treeVersion = 0;
  readonly commitDrafts = new Map<string, string>();
  gitRemote = '';
  gitFolders = false;
  gitFilter = '';
  gitCollapsed = new Set<string>();
  gitScroll = 0;
  gitAttempt = new Map<string, number>();
  gitMissing = new Set<string>();
  gitFailed = new Map<string, string>();
  gitFetching = '';
  gitRetry?: { key: string; branch: string; head: string };
  gitFetched = new Map<string, number>();
  gitNotice = '';
  gitPending = '';
  terminals = Array.from({ length: 4 }, () => ({ running: false, generation: 0 }));
  slot = 0;
  consoleOpen = false;
  shellPending = false;
  get consoleRunning() { return this.shellPending || this.terminals.some(item => item.running); }
  async openShell(create = false) {
    if (this.shellPending) return;
    if (!create && this.terminals.some(item => item.running)) {
      if (!this.terminals[this.slot].running) this.slot = this.terminals.findIndex(item => item.running);
      this.consoleOpen = true;
      this.update();
      return;
    }
    const slot = this.terminals.findIndex(item => !item.running);
    if (slot < 0) throw Error('最多同时打开 4 个终端');
    this.shellPending = true;
    this.update();
    try {
      await this.call('shell', '', { slot });
      this.terminals[slot].generation++;
      this.terminals[slot].running = true;
      this.slot = slot;
      this.consoleOpen = true;
    } finally { this.shellPending = false; this.update(); }
  }
  async closeShell(slot: number) {
    if (this.shellPending || !this.terminals[slot].running) return;
    this.shellPending = true;
    this.update();
    try {
      await this.call('stop_console', '', { slot });
      this.shellExited(slot);
    } finally { this.shellPending = false; this.update(); }
  }
  shellExited(slot: number) {
    const terminal = this.terminals[slot];
    terminal.running = false;
    terminal.generation++;
    if (this.slot === slot) {
      const next = this.terminals.findIndex(item => item.running);
      if (next < 0) this.consoleOpen = false;
      else this.slot = next;
    }
    this.update();
  }
  diskRevision = '';
  private sync = 0;
  insert?: (text: string) => void;
  private revision = 0;
  private listeners = new Set<() => void>();
  private request = 0;
  constructor(info: ProjectInfo, storage?: Pick<Storage, 'getItem' | 'setItem'>) {
    this.info = info;
    if (!info.recentId) return;
    try {
      this.storage = storage ?? globalThis.localStorage;
      const saved = JSON.parse(this.storage?.getItem(this.filesKey) || '{}');
      const paths = (list: unknown, limit: number) => Array.isArray(list) ? list.filter((path): path is string =>
        typeof path === 'string' && path.split('/').every(part => part && !['.', '..', '.git'].includes(part.toLowerCase()))).slice(0, limit) : [];
      this.favorites = paths(saved.favorites, 40);
      if (typeof saved.gitRemote === 'string') this.gitRemote = saved.gitRemote;
      this.gitFolders = saved.gitFolders === true;
      const prefs = saved.preferences;
      if (prefs) this.preferences = { font: Number.isInteger(prefs.font) && prefs.font >= 10 && prefs.font <= 26 ? prefs.font : 13,
        wrap: prefs.wrap === true, spaces: prefs.spaces === true, indent: prefs.indent === 4 ? 4 : 2 };
      if (typeof saved.rules === 'string') this.rules = saved.rules.slice(0, 3000);
      if (Array.isArray(saved.todos)) this.todos = saved.todos.slice(0, 40).flatMap((item: { title?: string; done?: boolean }) =>
        typeof item?.title === 'string' ? [{ title: item.title.slice(0, 160), done: item.done === true }] : []);
      this.recentFiles = paths(saved.recent, 12);
      if (saved.layout) this.layout = { paths: [...new Set(paths(saved.layout.paths, 12))], active: saved.layout.active, split: saved.layout.split, pinned: paths(saved.layout.pinned, 12), expanded: paths(saved.layout.expanded, 80), cursors: saved.layout.cursors };
    } catch { return; }
  }
  persistFiles(notify = true) {
    try { this.storage?.setItem(this.filesKey, JSON.stringify({ gitRemote: this.gitRemote, gitFolders: this.gitFolders, favorites: this.favorites, recent: this.recentFiles, layout: this.layout, rules: this.rules, todos: this.todos, preferences: this.preferences })); }
    catch { this.storage = undefined; }
    if (notify) this.update();
  }
  rememberCursor(tab: Tab, position: number) {
    if (!this.layout || !this.tabs.includes(tab) || tab.cursor === position) return;
    tab.cursor = position;
    this.layout.cursors = { ...this.layout.cursors, [tab.path]: position };
    this.persistFiles(false);
  }
  rememberLayout() {
    this.layout = { paths: this.tabs.map(tab => tab.path), active: this.active, split: this.split, pinned: [...this.pinned], expanded: [...this.expanded].slice(0, 80),
      cursors: Object.fromEntries(this.tabs.map(tab => [tab.path, tab.cursor ?? 0])) };
    this.persistFiles();
  }
  async restoreLayout() {
    const saved = this.layout;
    if (!saved || this.tabs.length || this.busy) return;
    this.busy = true; this.update();
    try {
      const restored: Tab[] = [];
      for (const path of saved.paths) {
        const media = /\.(png|jpe?g|gif|webp|avif|bmp|ico|pdf)$/i.test(path);
        const content = media ? this.call('location', path).then(() => '') : this.call<string>('read', path);
        const text = await content.catch(() => undefined);
        const cursor = saved.cursors?.[path];
        if (text !== undefined) restored.push({ path, base: text, text, media,
          cursor: typeof cursor === 'number' && Number.isSafeInteger(cursor) && cursor >= 0 ? Math.min(cursor, text.replaceAll('\r\n', '\n').length) : 0 });
      }
      if (this.tabs.length || this.layout !== saved) return;
      const exists = (path: string) => restored.some(tab => tab.path === path);
      this.tabs = restored;
      this.active = exists(saved.active) ? saved.active : restored[0]?.path ?? '';
      this.split = exists(saved.split) && saved.split !== this.active ? saved.split : '';
      this.pinned = new Set(saved.pinned.filter(exists));
      this.expanded = new Set(saved.expanded);
      this.rememberLayout();
      return saved.paths.length - restored.length;
    } finally { this.busy = false; this.update(); }
  }
  pinTab(path: string) {
    if (this.pinned.has(path)) this.pinned.delete(path); else this.pinned.add(path);
    this.tabs.sort((left, right) => Number(this.pinned.has(right.path)) - Number(this.pinned.has(left.path)));
    this.rememberLayout();
  }
  moveTab(path: string, target: string) {
    const from = this.tabs.findIndex(tab => tab.path === path), to = this.tabs.findIndex(tab => tab.path === target);
    if (from < 0 || to < 0 || this.pinned.has(path) !== this.pinned.has(target)) return;
    this.tabs.splice(to, 0, ...this.tabs.splice(from, 1));
    this.rememberLayout();
  }
  track(path: string) {
    if (!path || this.recentFiles[0] === path) return;
    this.recentFiles = [path, ...this.recentFiles.filter(item => item !== path)].slice(0, 12);
    this.persistFiles();
  }
  clearRecent() { this.recentFiles = []; this.persistFiles(); }
  pin(path: string) {
    this.favorites = this.favorites.includes(path) ? this.favorites.filter(item => item !== path) : [path, ...this.favorites].slice(0, 40);
    this.persistFiles();
  }
  relocate(from: string, to?: string) {
    const remap = (paths: string[]) => [...new Set(paths.flatMap(path => {
      if (path !== from && !path.startsWith(`${from}/`)) return [path];
      return to ? [to + path.slice(from.length)] : [];
    }))];
    this.favorites = remap(this.favorites);
    this.recentFiles = remap(this.recentFiles);
    this.contextFiles = remap(this.contextFiles);
    this.expanded = new Set(remap([...this.expanded]));
    this.persistFiles();
  }
  toggleContext(path: string) {
    if (this.contextFiles.includes(path)) this.contextFiles = this.contextFiles.filter(item => item !== path);
    else {
      reference(path, 1, '');
      if (this.contextFiles.length >= 8) throw Error('最多选择 8 个上下文文件');
      this.contextFiles = [...this.contextFiles, path];
    }
    this.update();
  }
  async contextBundle() {
    const paths = this.contextFiles;
    let result = '';
    for (const path of paths) {
      reference(path, 1, '');
      const text = await this.call<string>('read', path);
      if (paths !== this.contextFiles) throw Error('上下文选择已变化，请重试');
      result += (result ? '\n\n' : '') + reference(path, 1, text);
      if (result.length > 12000) throw Error('上下文合计超过 12000 字，请减少文件或改用选区');
    }
    return result;
  }
  get dirty() { return this.tabs.some(tab => tab.saving || tab.base !== tab.text); }
  subscribe = (listener: () => void) => {
    this.listeners.add(listener);
    return () => { this.listeners.delete(listener); };
  };
  snapshot = () => this.revision;
  update = () => {
    if (this.suggestion && (!this.tabs.includes(this.suggestion.tab) || this.suggestion.path !== this.suggestion.tab.path)) this.suggestion = undefined;
    this.revision++; this.listeners.forEach(listener => listener());
  };
  async call<T>(action: string, path = '', extra: { base?: string; text?: string; slot?: number; filters?: SearchFilters; progress?: import('@tauri-apps/api/core').Channel<SearchResults['items']> } = {}) {
    const args = { id: this.info.id, action, path, ...extra };
    if (['commit', 'amend', 'git_operation', 'discard_worktree'].includes(action)) {
      const { invokeWithDialog } = await import('../../lib/desktop-dialog');
      return invokeWithDialog<T>('project_action', args);
    }
    const { invoke } = await import('@tauri-apps/api/core');
    return invoke<T>('project_action', args);
  }
  async resolveReference(path: string, kind: 'name' | 'path') {
    try {
      await this.call('location', path);
      return { path };
    } catch (reason) {
      if (!/\bos error 2\b|no such file or directory/i.test(String(reason))) throw reason;
    }
    const deleted = [...this.codes].filter(([file, code]) =>
      (file === path || (kind === 'name' && file.endsWith(`/${path}`))) && gitBadge(code) === 'D');
    if (kind === 'name') {
      const { items, limited } = await this.call<SearchResults>('names', path, { filters: { include: path } });
      const matches = items.filter(item => !item.folder && item.path.split('/').pop() === path);
      if (limited || matches.length > 1 || (matches.length && deleted.length)) {
        return { search: true, message: `无法唯一确定 ${path}，请在搜索结果中选择` };
      }
      if (matches.length === 1) return { path: matches[0].path };
    }
    return { message: deleted.length ? `文件已删除：${deleted.map(([file]) => file).join('、')}` : `当前项目中未找到文件：${path}` };
  }
  async ticket(agent: string, chat: string, turn: string, plugin?: string, batch?: { draft: string; name: string }[], pluginDelivery = false) {
    if (!this.info.trusted) throw Error('只读项目不能执行任务');
    if (!this.running) throw Error('任务已取消');
    if (this.dirty || this.busy) throw Error('请先保存项目文件并等待操作完成');
    const { invoke } = await import('@tauri-apps/api/core');
    return invoke<string>('project_ticket', { id: this.info.id, agent, chat, turn, plugin, batch, pluginDelivery });
  }
  async synchronize() {
    const token = ++this.sync;
    this.treeVersion++;
    this.update();
    const refreshed = Promise.all([this.refresh(), this.review.load()]);
    await Promise.all(this.tabs.map(async tab => {
      if (tab.media || tab.saving) return;
      const original = tab.base;
      const text = await this.call<string>('read', tab.path).catch(() => undefined);
      const index = this.tabs.indexOf(tab);
      if (token !== this.sync || index < 0 || tab.saving || tab.base !== original) return;
      tab.conflict = text === undefined || (tab.text !== original && text !== original);
      if (tab.conflict || text === undefined || text === original) return;
      this.tabs[index] = { path: tab.path, base: text, text };
    }));
    await refreshed;
    if (token === this.sync) this.update();
  }
  async refresh() {
    if (!this.info.trusted || this.info.pluginOnly) return;
    const token = ++this.request;
    try {
      const status = await this.call<Status | null>('status');
      if (token !== this.request) return;
      this.status = status;
      this.codes = new Map(status?.files.map(file => [file.path, file.code]));
      this.folderBadges = folderBadges(status?.files ?? []);
      this.gitError = '';
    } catch (error) {
      if (token !== this.request) return;
      this.gitError = String(error);
    }
    this.update();
  }
  close() { void this.call('close').catch(() => undefined); }
}
