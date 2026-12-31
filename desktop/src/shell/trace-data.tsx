import { createContext, useContext, useEffect, useMemo, useRef, useState, type ReactNode } from 'react';
import { API } from '../lib/api';
import { store, useApp } from '../lib/store';
import { visibleInterval } from '../lib/visibility';
import { mergeEvents, projectTurns, type TraceEvent, type TraceTurn } from '../lib/trajectory';
import type { ChatMessage } from '../lib/types';

export interface TraceSource { agent: string; query: string; chat?: string; child?: number }
const empty: TraceEvent[] = [];

export function useTrace(source: TraceSource, running: boolean, enabled = true) {
  const {agent, query, chat, child} = source;
  const key = JSON.stringify([agent, query, child]);
  const [state, set] = useState({key, events:empty, more:false, failed:false, loading:false});
  const rows = state.key === key ? state.events : empty;
  const turns = useMemo(() => projectTurns(rows), [rows]);
  const fetchPage = useRef<(older?: boolean) => void>(() => {});
  const cache = useRef({key, events:empty, more:false});
  useEffect(() => {
    if (!enabled || !query) return;
    if (cache.current.key !== key) cache.current = {key, events:empty, more:false};
    const data = cache.current;
    const controller = new AbortController();
    const {signal} = controller;
    let pending = false, queued = false, wantOlder = false;
    let timer: number | undefined;
    const schedule = () => {
      if (timer !== undefined || document.hidden) return;
      timer = window.setTimeout(() => { timer = undefined; void read(); }, 120);
    };
    async function read(older = false) {
      if (signal.aborted) return;
      if (pending) { queued = true; wantOlder ||= older; return; }
      pending = true;
      const params = new URLSearchParams(query);
      if (child) params.set('child',String(child));
      const edge = older ? data.events[0] : data.events.at(-1);
      if (edge) params.set(older ? 'before' : 'after', String(edge.seq));
      if (!edge || older) set({...data, failed:false, loading:true});
      try {
        const page = await API.trajectory(agent,params,signal);
        if (signal.aborted) return;
        if (!Array.isArray(page?.events)) throw new Error('缺少轨迹数据');
        data.events = mergeEvents(data.events,page.events);
        if (older || !edge) data.more = page.more;
        else if (page.more && page.events.length) queued = true;
        set({...data,failed:false,loading:false});
      } catch {
        if (!signal.aborted) set({...data,failed:true,loading:false});
      } finally {
        pending = false;
        if (queued && !signal.aborted) {
          queued = false;
          const back = wantOlder;
          wantOlder = false;
          void read(back);
          if (back) schedule();
        }
      }
    }
    fetchPage.current = read;
    const changed = (owner: string, id: string, seq: number) => {
      if (owner === agent && id === chat && !child && seq > (data.events.at(-1)?.seq ?? 0)) schedule();
    };
    store.trajectoryListeners.add(changed);
    const stop = running ? visibleInterval(schedule,child ? 2000 : 5000) : undefined;
    const visible = () => { if (!document.hidden) schedule(); };
    document.addEventListener('visibilitychange',visible);
    void read();
    return () => {
      controller.abort(); stop?.(); window.clearTimeout(timer);
      document.removeEventListener('visibilitychange',visible);
      store.trajectoryListeners.delete(changed);
    };
  }, [agent,query,key,chat,child,running,enabled]);
  return {source, turns, running, more:state.key === key && state.more, failed:state.key === key && state.failed,
    loading:state.key === key && state.loading, refresh:fetchPage};
}

export type TraceData = ReturnType<typeof useTrace>;
export const TraceContext = createContext<TraceData | null>(null);

export function TraceProvider({children}: {children: ReactNode}) {
  const app = useApp();
  const session = app.sessions.find(entry => entry.id === app.activeId);
  const chat = session?.chatId;
  const query = chat && !session.accountId && (!session.channel || session.channel === 'ws')
    ? new URLSearchParams({chat_id:chat}).toString() : session?.serverId ? new URLSearchParams({session_id:session.serverId}).toString() : '';
  const running = app.runSince !== null || !!app.remoteTurn;
  const enabled = app.view === 'chat' && app.live && !session?.demo && app.activeId !== 'new';
  const data = useTrace({agent:app.agentId,query,chat},running,enabled && app.conn === 'ready');
  return <TraceContext.Provider value={enabled ? data : null}>{children}</TraceContext.Provider>;
}

export function matchTurn(turns: TraceTurn[], msg: ChatMessage) {
  if (msg.traceId) return turns.find(turn => turn.id === msg.traceId);
  const call = msg.tools?.find(tool => tool.callId)?.callId;
  if (call) return turns.find(turn => turn.items.some(item => item.children.some(child => child.start.payload.call_id === call)));
  if (!msg.startedAt) return;
  const latest = turns.at(-1);
  if (latest?.start && latest.start.time >= msg.startedAt - 1000 && (!msg.finishedAt || latest.start.time <= msg.finishedAt)) return latest;
}

export function useMessageTrace(msg: ChatMessage) {
  const data = useContext(TraceContext);
  return data && matchTurn(data.turns, msg);
}
