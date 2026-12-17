import type { ArtifactDraft, ChatMessage, DraftEvent, ToolCall } from './types';

export interface Artifact {
  path: string;
  name: string;
  revision: string;
  action: string;
  turn: string;
  order: number;
  project?: boolean;
  draft?: ArtifactDraft;
}

export function updateDrafts(drafts: ArtifactDraft[] = [], event: DraftEvent): ArtifactDraft[] {
  const current = drafts.find(item => item.id === event.id);
  if (event.type === 'artifact_start') {
    const others = drafts.filter(item => item.path !== event.path);
    if (current || others.length >= 16) return drafts;
    return [...others, { id: event.id, path: event.path, text: '', seq: 0, status: 'writing' }];
  }
  if (!current) return drafts;
  if (event.type === 'artifact_cancelled') return drafts.filter(item => item !== current);
  if (current.status === 'failed') return drafts;
  let next: ArtifactDraft;
  if (event.type === 'artifact_ready') {
    next = { ...current, status: 'ready', callId: event.callId ?? current.callId,
      truncated: current.truncated || event.truncated || (event.seq !== undefined && event.seq !== current.seq) };
  } else {
    if (current.status !== 'writing' || current.truncated || event.seq < current.seq) return drafts;
    next = event.seq !== current.seq || current.text.length + event.delta.length > 32768
      ? { ...current, truncated: true }
      : { ...current, seq: current.seq + 1, text: current.text + event.delta };
  }
  return drafts.map(item => item === current ? next : item);
}

export function settleDrafts(message: ChatMessage, tool: ToolCall) {
  if (!message.drafts || tool.name !== 'write_file' || tool.status === 'run') return message.drafts;
  const root = message.projectTurn && `${message.projectTurn}/`;
  const saved = new Set(tool.changes?.map(change => {
    const path = change.path.replaceAll('\\', '/');
    if (root && path.startsWith('/')) return path.startsWith(root) ? artifactPath(path.slice(root.length)) : undefined;
    return artifactPath(path);
  }));
  return message.drafts.flatMap<ArtifactDraft>(draft => {
    if (draft.callId && draft.callId !== tool.callId) return [draft];
    if (saved.has(draft.path)) return [];
    return draft.callId ? [{ ...draft, status: 'failed' }] : [draft];
  });
}

export function artifactPath(raw: string): string | undefined {
  const path = raw.replaceAll('\\', '/').replace(/^(?:[A-Za-z]:)?\/(?:[^/]+\/)*?workspace\//, '').replace(/^\.\//, '');
  if (!path || path.length > 1024 || /[:\x00-\x1f\x7f]/.test(path) || path.split('/').some(part =>
    !part.trim() || part.startsWith('.') || ['node_modules', '__pycache__'].includes(part))) return;
  return path;
}

export function collectArtifacts(messages: ChatMessage[], projectRoot?: string): Artifact[] {
  const files = new Map<string, Artifact>();
  for (const [order, message] of messages.entries()) {
    if (message.projectTurn && message.projectTurn !== projectRoot) continue;
    const record = (raw: string, action: string, revision: string) => {
      let candidate = raw.replaceAll('\\', '/');
      const inRoot = !!projectRoot && candidate.startsWith(`${projectRoot}/`);
      const project = inRoot || !!message.projectTurn;
      if (inRoot) candidate = candidate.slice(projectRoot.length + 1);
      if (project && /^(?:[A-Za-z]:|\/)/.test(candidate)) return;
      const path = artifactPath(candidate);
      if (!path) return;
      if (action === '删除') {
        if (files.get(path)?.project === project) files.delete(path);
      } else files.set(path, { path, action, revision, name: path.split('/').pop()!, turn: message.id, order, project });
    };
    if (message.artifact?.path) record(message.artifact.path, '生成', message.id);
    for (const tool of message.tools ?? []) {
      tool.changes?.forEach((change, index) => record(change.path, change.action, `${message.id}:${tool.id}:${index}`));
    }
    if (message.streaming) for (const draft of message.drafts ?? []) {
      const waiting = message.approval?.tool === 'write_file' && !message.approval.resolution;
      const action = draft.status === 'failed' ? '未保存' : draft.status === 'writing' ? '生成中' : waiting ? '待审批' : '待保存';
      files.set(draft.path, { path: draft.path, name: draft.path.split('/').pop()!, draft, action, order,
        turn: message.id, project: !!message.projectTurn, revision: `${draft.id}:${draft.seq}:${action}:${!!draft.truncated}` });
    }
  }
  return [...files.values()];
}

export function primaryArtifact(files: Artifact[]): Artifact | undefined {
  const priority = [/^index\.html?$/i, /\.html?$/i, /\.pdf$/i, /\.(docx|pptx|xlsx?|xlsm|ods|odt|odp|epub)$/i,
    /\.(md|markdown|mdx)$/i, /\.(csv|tsv)$/i, /\.(png|jpe?g|webp|gif|mp4|mp3|svg)$/i];
  for (const pattern of priority) {
    const match = files.find(file => pattern.test(file.name));
    if (match) return match;
  }
  return files[0];
}

export interface OutputState {
  browsing?: 'landing' | 'list';
  listOptions?: import('./output-list').ListOptions;
  runTarget?: string;
  tabs: string[];
  active?: string;
  known: Map<string, string>;
  automatic?: string;
  pinnedSelection?: boolean;
  reading?: { turn: string; path: string; top: number };
  updated?: Set<string>;
  manual?: 'run' | 'ctx' | 'out' | 'project' | 'closed';
  project?: import('../features/project/model').Project;
}

export function syncOutput(state: OutputState, files: Artifact[], liveTurn?: string) {
  const generated = state.browsing === 'landing' && liveTurn ? primaryArtifact(files.filter(file =>
    file.turn === liveTurn && !file.draft && /\.html?$/i.test(file.name) && state.known.get(file.path) !== file.revision)) : undefined;
  const next = new Map(files.map(file => [file.path, file.revision]));
  const added = files.filter(file => !state.known.has(file.path));
  const updated = state.updated ??= new Set();
  for (const path of updated) if (!next.has(path)) updated.delete(path);
  for (const file of files) {
    if (state.known.has(file.path) && state.known.get(file.path) !== file.revision && file.path !== state.active) updated.add(file.path);
  }
  state.known = next;
  state.tabs = state.tabs.filter(path => next.has(path));
  if (state.active && !next.has(state.active)) state.active = state.tabs[0];
  if (state.reading && !next.has(state.reading.path)) state.reading = undefined;
  if (state.browsing) {
    if (generated) {
      state.browsing = undefined;
      if (!state.tabs.includes(generated.path)) state.tabs.push(generated.path);
      state.active = state.automatic = generated.path;
      updated.delete(generated.path);
    }
    return;
  }
  if (/\.html?$/i.test(state.active ?? '') && added.every(file => /\.(css|m?js)$/i.test(file.name))) return;
  const incoming = added.filter(file => file.draft).at(-1);
  if (incoming) {
    if (state.pinnedSelection && state.active) return;
    if (state.automatic) state.tabs = state.tabs.filter(path => path !== state.automatic);
    if (!state.tabs.includes(incoming.path)) state.tabs.push(incoming.path);
    state.active = state.automatic = incoming.path;
    updated.delete(incoming.path);
    return;
  }
  if (!added.length) return;
  const latest = added.reduce((last, file) => file.order >= last.order ? file : last);
  const turn = files.filter(file => file.turn === latest.turn);
  const primary = primaryArtifact(turn)!;
  if (!added.includes(primary) && !added.some(file => /\.html?$/i.test(file.name))) return;
  if (state.automatic && state.automatic !== primary.path && turn.some(file => file.path === state.automatic && !/\.html?$/i.test(file.name))) {
    state.tabs = state.tabs.filter(path => path !== state.automatic);
  }
  const candidates = [primary, ...added.filter(file => file !== primary && /\.html?$/i.test(file.name))];
  for (const file of candidates.slice(0, 4)) {
    if (added.includes(file) && !state.tabs.includes(file.path)) state.tabs.push(file.path);
  }
  if (!state.active || !state.pinnedSelection) {
    state.active = state.tabs.includes(primary.path) ? primary.path : state.tabs.at(-1);
    state.automatic = state.active;
  }
  if (state.active) updated.delete(state.active);
}
