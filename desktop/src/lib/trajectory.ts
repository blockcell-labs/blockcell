import { cacheBreakdown, type SessionReport } from './token-usage.ts';

type Usage = { input_tokens?: number | null; output_tokens?: number | null; total_tokens?: number | null;
  cache_read_tokens?: number | null; cache_creation_tokens?: number | null };

export interface TracePayload {
  label?: string; tool?: string; name?: string; version?: string; call_id?: string; task_id?: string; success?: boolean;
  model?: string; provider?: string; finish_reason?: string; usage?: Usage; phase?: string; environment?: string;
  message_count?: number; tool_count?: number; system_bytes?: number; tool_schema_bytes?: number;
  context?: NonNullable<SessionReport['request']>['tokens']; fingerprints?: {system?: string; tools?: string};
  approval_id?: string; scope?: string; decision?: string; duration_ms?: number; delay_ms?: number; attempt?: number; failure?: string; elapsed_ms?: number;
  timing?: {http_status?: number; first_byte_ms?: number; first_output_ms?: number; generation_ms?: number; timeout_phase?: string};
  outcome?: string; is_error?: boolean; has_error?: boolean; code?: string; compactor?: string;
  tokens_before?: number; tokens_after?: number; summarized_messages?: number; retained_messages?: number;
  content?: string; arguments?: Record<string, unknown>; result?: unknown; error?: unknown; summary?: string;
}

export interface TraceEvent {
  time: number; seq: number; kind: string; turn?: string | null; step?: number | null; payload: TracePayload;
}

export interface TraceItem {
  type: 'request' | 'tool' | 'child' | 'approval' | 'skill' | 'compaction' | 'gap' | 'reply';
  start: TraceEvent; end?: TraceEvent; ms?: number; bad: boolean;
  children: TraceItem[]; activity: TraceEvent[]; previous?: TraceItem;
}

export interface TraceTurn {
  id: string; label?: string; start?: TraceEvent; end?: TraceEvent; items: TraceItem[];
  requests: number; tools: number; retries: number; errors: number; total: number; reported: number;
}

export function mergeEvents(current: TraceEvent[], incoming: TraceEvent[]) {
  if (!incoming.length) return current;
  if (!current.length || incoming[0].seq > current.at(-1)!.seq) return current.concat(incoming);
  if (incoming.at(-1)!.seq < current[0].seq) return incoming.concat(current);
  const rows = new Map(current.map(row => [row.seq, row]));
  for (const row of incoming) rows.set(row.seq, row);
  return [...rows.values()].sort((left, right) => left.seq - right.seq);
}

export function duration(start?: TraceEvent, end?: TraceEvent) {
  return start && end && end.time >= start.time ? end.time - start.time : undefined;
}

export function elapsed(ms?: number | null) {
  if (ms == null) return '—';
  if (ms < 1000) return `${ms}ms`;
  if (ms < 60000) return `${(ms / 1000).toFixed(2)}s`;
  return `${Math.floor(ms / 60000)}分${Math.floor(ms / 1000) % 60}秒`;
}

const timingKinds = ['approval','tool','compaction','request'] as const;
type TimingKind = typeof timingKinds[number];

export function timingSummary(turn: TraceTurn) {
  if (!turn.start || !turn.end) return;
  const changes: {at:number; kind: TimingKind; delta:number}[] = [];
  for (const entry of turn.items.flatMap(parent => [parent,...parent.children])) {
    const kind = timingKinds.find(key => key === entry.type);
    if (!kind || !entry.ms || !entry.end) continue;
    const from = Math.max(entry.start.time,turn.start.time);
    const until = Math.min(entry.start.time + entry.ms,turn.end.time);
    if (until <= from) continue;
    changes.push({at:from, kind, delta:1},{at:until,kind,delta:-1});
  }
  const totals = {request:0, tool:0, approval:0, compaction:0, other:0};
  const active = {...totals};
  let time = turn.start.time;
  for (const {at, kind, delta} of changes.sort((left,right) => left.at-right.at)) {
    const category = timingKinds.find(key => active[key] > 0) ?? 'other';
    totals[category] += at - time;
    active[kind] += delta;
    time = at;
  }
  totals.other += Math.max(0,turn.end.time-time);
  return totals;
}

export function requestUsage(usage: Usage = {}) {
  const input = usage.input_tokens ?? null;
  const output = usage.output_tokens ?? null;
  const total = usage.total_tokens ?? (input !== null && output !== null ? input + output : null);
  const cache = cacheBreakdown({input, cache_input: input, cache_read: usage.cache_read_tokens ?? null});
  return {input, output, total, read: usage.cache_read_tokens, write: usage.cache_creation_tokens, ...cache};
}

export function contextChanges(current: TracePayload, previous: TracePayload) {
  function change(key: 'system' | 'tools') {
    const now = current.fingerprints?.[key], before = previous.fingerprints?.[key];
    return !now || !before ? '未记录' : now === before ? '未变化' : '已变化';
  }
  return {system: change('system'), tools: change('tools')};
}

export function editDiff(args?: Record<string, unknown>): string {
  if (!args) return '';
  const patch = args.patch ?? args.input;
  if (typeof patch === 'string') return patch;
  const lines = (text: unknown, sign: string) => typeof text === 'string' && text ? text.split('\n').map(line => `${sign} ${line}`) : [];
  const files = Array.isArray(args.files) ? args.files : [args];
  return files.flatMap(file => {
    const header = file?.path ? [`@@ ${file.path} @@`] : [];
    if (file?.delete) return [...header,'- 删除文件'];
    if (file?.move_to) return [...header,`+ 移至 ${file.move_to}`];
    if (typeof file?.content === 'string') return [...header,...lines(file.content,'+')];
    const edits: Record<string,unknown>[] = Array.isArray(file?.edits) ? file.edits : [file];
    return [...header,...edits.flatMap(edit => [...lines(edit?.old_text ?? edit?.old_string, '-'), ...lines(edit?.new_text ?? edit?.new_string, '+')])];
  }).join('\n');
}

function item(type: TraceItem['type'], start: TraceEvent): TraceItem {
  return {type, start, children: [], activity: [], bad: false};
}

function settled(entry: TraceItem, end: TraceEvent, bad = false) {
  entry.end = end;
  entry.ms = end.payload.duration_ms ?? (entry.start === end ? undefined : duration(entry.start, end));
  entry.bad = bad;
  return entry;
}

export function projectTurns(events: TraceEvent[]): TraceTurn[] {
  const turns = new Map<string, TraceTurn>();
  const requests = new Map<string, TraceItem>();
  const pending = new Map<string, TraceItem>();
  const calls = new Map<string, {turn:TraceTurn; parent?:TraceItem; label?:string}>();
  const members = new Map<string, TraceItem>();
  let previous: TraceItem | undefined;
  let latest: TraceTurn | undefined;
  for (const event of events) {
    const {kind, payload, step} = event;
    if (kind === 'session/start' || (!event.turn && (kind === 'assistant/message' || kind === 'turn/end'))) continue;
    if (kind === 'subagent/completed' && payload.task_id) {
      const member = members.get(payload.task_id);
      if (member) {
        settled(member, event, payload.success === false);
        members.delete(payload.task_id);
        continue;
      }
    }
    const owner = kind === 'subagent/spawn' && payload.call_id ? calls.get(payload.call_id) : undefined;
    const id = event.turn ?? owner?.turn.id ?? (kind === 'subagent/spawn' ? latest?.id : undefined) ?? 'outside';
    let turn = turns.get(id);
    if (!turn) {
      turn = {id, items: [], requests:0, tools:0, retries:0, errors:0, total:0, reported:0};
      turns.set(id, turn);
    }
    if (event.turn) latest = turn;
    const key = `${id}:${step ?? ''}`;
    const request = requests.get(key);
    const list = request?.children ?? turn.items;
    const approval = `${key}:approval:${payload.approval_id}`;
    const tool = `${key}:tool:${payload.call_id}`;
    const compact = `${id}:compaction`;
    function finish(pair: string, type: TraceItem['type'], failed: boolean) {
      let entry = pending.get(pair);
      if (!entry) { entry = item(type, event); list.push(entry); }
      settled(entry, event, failed);
      pending.delete(pair);
    }
    switch (kind) {
      case 'turn/start': turn.start = event; break;
      case 'user/message': turn.label ??= payload.label; break;
      case 'turn/end': turn.end = event; break;
      case 'model/request': {
        const next = item('request', event);
        next.previous = previous;
        previous = next;
        turn.items.push(next);
        requests.set(key, next);
        turn.requests++;
        break;
      }
      case 'model/request-error':
      case 'model/response': {
        const result = request ?? item('request', event);
        if (!request) { turn.items.push(result); requests.set(key,result); turn.requests++; }
        settled(result, event, kind === 'model/request-error');
        const {total} = requestUsage(payload.usage);
        if (total !== null) { turn.total += total; turn.reported++; }
        break;
      }
      case 'run/activity':
        if (payload.phase === 'approval_start') {
          const entry = item('approval', event);
          pending.set(approval,entry);
          list.push(entry);
        } else if (payload.phase === 'approval_end') {
          finish(approval,'approval',payload.decision !== 'approved');
        } else {
          request?.activity.push(event);
        }
        break;
      case 'assistant/attempt': request?.activity.push(event); break;
      case 'tool/call': {
        if (payload.call_id) calls.set(payload.call_id,{turn,parent:request,label:payload.label});
        const entry = item('tool',event);
        const wait = duration(request?.end,event);
        if (wait && wait >= 1000 && request?.end && !list.length) {
          list.push({...item('gap',request.end),end:event,ms:wait});
        }
        pending.set(tool,entry);
        list.push(entry);
        turn.tools++;
        break;
      }
      case 'tool/result':
        if (!pending.has(tool)) turn.tools++;
        finish(tool, 'tool', payload.is_error === true || (!!payload.outcome && payload.outcome !== 'succeeded'));
        break;
      case 'subagent/spawn': {
        const entry = item('child',owner?.label ? {...event,payload:{...payload,label:owner.label}} : event);
        if (payload.task_id) members.set(payload.task_id,entry);
        (owner?.turn === turn && owner.parent ? owner.parent.children : list).push(entry);
        break;
      }
      case 'subagent/completed': list.push(settled(item('child',event),event,payload.success === false)); break;
      case 'compaction/start': {
        const entry = item('compaction',event);
        pending.set(compact,entry);
        list.push(entry);
        break;
      }
      case 'compaction':
      case 'compaction/end': finish(compact,'compaction',!!payload.has_error); break;
      case 'skill/load': list.push(settled(item('skill',event),event)); break;
      case 'assistant/message': list.push(settled(item('reply',event),event)); break;
    }
  }
  for (const turn of turns.values()) {
    for (const entry of turn.items) {
      const count = (phase: string) => entry.activity.filter(event => event.payload.phase === phase).length;
      turn.retries += Math.max(count('retry'),count('attempt_start')-1, count('attempt_end')-1);
      turn.errors += Number(entry.bad) + entry.children.filter(node => node.bad).length;
    }
  }
  return [...turns.values()].filter(turn => turn.start || turn.end || turn.items.length);
}

export function livePhase(turn?: TraceTurn) {
  if (!turn || turn.end) return;
  const latest = turn.items.at(-1);
  if (!latest) return '正在准备请求';
  const active = [latest,...latest.children].filter(entry => !entry.end);
  const approval = active.find(entry => entry.type === 'approval');
  if (approval) return approval.start.payload.scope === 'path' ? '等待路径授权' : '等待操作授权';
  if (active.some(entry => entry.type === 'compaction')) return '正在压缩上下文';
  const tool = active.find(entry => entry.type === 'tool');
  if (tool) return `正在执行 ${tool.start.payload.tool ?? '工具'}`;
  if (latest.type === 'request' && !latest.end) {
    const data = latest.activity.at(-1)?.payload;
    if (data?.phase === 'retry') {
      const reason = data.failure === 'rate_limited' ? '模型限流' : '请求失败';
      const retry = data.attempt ? `第 ${data.attempt} 次重试` : '重试';
      return `${reason} · ${data.delay_ms ? `${retry}前等待 ${Math.ceil(data.delay_ms / 1000)} 秒` : `等待${retry}`}`;
    }
    if (data?.phase === 'first_delta') return '正在接收模型响应';
    if (data?.phase === 'attempt_end') return '正在处理模型结果';
    return '等待模型响应';
  }
  const members = turn.items.flatMap(entry => [entry, ...entry.children]).filter(entry => entry.type === 'child' && !entry.end);
  if (members.length) return `${members.length} 个子 Agent 正在执行`;
  return latest.type === 'reply' ? '正在整理回复' : '正在处理结果';
}
