import { memo, useContext, useEffect, useLayoutEffect, useMemo, useRef, useState, type RefObject } from 'react';
import { createPortal } from 'react-dom';
import { MessageComposer } from '../components/composer';
import { CopyButton, IconButton } from '../components/CopyButton';
import { Icon } from '../components/icons';
import { MessageRow } from '../components/message';
import { ApprovalCard } from '../components/approval-card';
import { decodeApproval } from '../lib/approval';
import { store } from '../lib/store';
import type { RemoteTurn } from '../lib/web-run-state';
import { CodingTeamActivity } from '../components/team-activity';
import { CardMemory, type CardState } from '../components/chat-card';
import type { ChatMessage, SessionSummary } from '../lib/types';
import { decodePage, decodeRange, expandReply, readOutline } from '../lib/history';
import { API } from '../lib/api';
import { useConversationWindow } from '../features/conversation/window';
import { useHistoryPages } from '../features/conversation/pages';

function QuestionNav({messages, root, jump, marker, session}: {messages: ChatMessage[]; root: RefObject<HTMLDivElement | null>; jump: (index:number) => void; marker?:ChatMessage; session?:SessionSummary}) {
  const [open, show] = useState(false);
  const [current, select] = useState(-1);
  const trigger = useRef<HTMLButtonElement>(null);
  const list = useRef<HTMLDivElement>(null);
  const questions = useMemo(() => messages.flatMap((message,index) => message.role === 'user' && message.text.trim() ? [{message,index}] : []), [messages]);
  const older = marker?.history?.count ?? 0;
  const count = older + questions.length;
  const [first, setFirst] = useState(() => Math.max(0,count-24));
  const page = useHistoryPages(marker,{start:first,end:open ? first+40 : 0},older,64,async (start,end,signal)=>{
    if (!session || !marker) throw new Error('会话不存在');
    return (await readOutline(session,marker,start,end,signal)).map(item=>item.question);
  });
  useLayoutEffect(() => {
    if (!open || !root.current) return;
    const pane = root.current.closest('.pane-body')!;
    const update = () => {
      const nodes = root.current?.querySelectorAll<HTMLElement>('[data-question]');
      if (!nodes) return;
      const top = pane.getBoundingClientRect().top + 32;
      let low = 0, high = nodes.length;
      while (low < high) {
        const mid = Math.floor((low + high) / 2);
        if (nodes[mid].getBoundingClientRect().top <= top) low = mid + 1;
        else high = mid;
      }
      const turn = nodes[Math.max(0,low-1)]?.closest<HTMLElement>('[data-turn]');
      if (turn) select(Number(turn.dataset.turn));
    };
    update();
    pane.addEventListener('scroll', update);
    return () => pane.removeEventListener('scroll', update);
  }, [open, root, messages.length]);
  useLayoutEffect(() => {
    if (!open || !list.current) return;
    const index = current < older ? current : older+questions.findIndex(item=>item.index===current-older);
    if (index>=0) list.current.scrollTop = index*32-list.current.clientHeight/2;
  }, [open,current,count,older]);
  if (count <= 5) return null;
  return <div className="question-rail"><nav aria-label="对话问题" onMouseEnter={() => show(true)}
    onMouseLeave={event => { if (!event.currentTarget.contains(document.activeElement)) show(false); }}
    onBlur={event => { if (!event.currentTarget.contains(event.relatedTarget)) show(false); }}
    onKeyDown={event => { if (event.key === 'Escape') { trigger.current?.focus(); show(false); event.stopPropagation(); } }}>
    <button ref={trigger} aria-label="问题导航" aria-expanded={open} onFocus={() => show(true)} onClick={() => show(true)}><span /></button>
    {open && <div ref={list} className="question-list" onScroll={event=>setFirst(Math.max(0,Math.floor(event.currentTarget.scrollTop/32)-10))}>
      {first>0 && <div style={{height:first*32}} />}
      {Array.from({length:Math.max(0,Math.min(40,count-first))},(_,order)=>{
        const number = first+order;
        const local = questions[number-older];
        const index = local ? older+local.index : number;
        const button = (text:string) => <button style={{height:32}} aria-current={current===index}
          onClick={()=>{show(false);jump(index);}}><small>{number+1}</small><span>{text.slice(0,120) || '历史记录'}</span></button>;
        return <div key={number} style={{height:32,overflow:'hidden'}}>{local ? button(local.message.text) : page(number,button)}</div>;
      })}
      {count>first+40 && <div style={{height:(count-first-40)*32}} />}
      <button onClick={() => { show(false); jump(-1); }}>回到最新</button>
    </div>}
  </nav></div>;
}

function SelectionActions({ root }: { root: RefObject<HTMLDivElement | null> }) {
  const composer = useContext(MessageComposer);
  const [selected, show] = useState<{ text: string; top: number; left: number }>();
  useEffect(() => {
    const hide = () => show(undefined);
    let timer: number;
    function update() {
      clearTimeout(timer);
      hide();
      const selection = document.getSelection();
      if (!selection?.rangeCount || selection.isCollapsed || !root.current) return;
      const range = selection.getRangeAt(0);
      const node = range.startContainer;
      const body = (node instanceof Element ? node : node.parentElement)?.closest('.msg.ai .md');
      if (!body || !root.current.contains(body) || !body.contains(range.endContainer) || !body.closest('.msg')?.querySelector('.message-actions')) return;
      const text = selection.toString();
      if (!text.trim()) return;
      const box = range.getBoundingClientRect();
      const left = Math.max(8, Math.min(window.innerWidth - 80, box.left + box.width / 2 - 33));
      const top = Math.max(8, Math.min(window.innerHeight - 44, box.top > 48 ? box.top - 42 : box.bottom + 5));
      timer = window.setTimeout(() => show({ text, left, top }), 100);
    }
    const dismiss = () => { clearTimeout(timer); hide(); };
    const escape = (event: KeyboardEvent) => { if (event.key === 'Escape') dismiss(); };
    document.addEventListener('selectionchange', update);
    document.addEventListener('keydown', escape);
    window.addEventListener('scroll', dismiss, true);
    window.addEventListener('resize', dismiss);
    return () => {
      clearTimeout(timer);
      document.removeEventListener('selectionchange', update);
      document.removeEventListener('keydown', escape);
      window.removeEventListener('scroll', dismiss, true);
      window.removeEventListener('resize', dismiss);
    };
  }, [root]);
  return selected && createPortal(<div role="toolbar" aria-label="选中文字操作" className="selection-actions"
    style={{ left: selected.left, top: selected.top }} onMouseDown={event => event.preventDefault()}>
    <CopyButton label="复制选中文字" text={selected.text} />
    {composer && <IconButton icon="i-quote" label="引用选中文字" onClick={() => {
      document.getSelection()?.removeAllRanges(); composer.current?.quote(selected.text); show(undefined);
    }} />}
  </div>, document.body);
}

function ArchivedReply({msg, compact, projectRoot}: {msg:ChatMessage; compact?:boolean; projectRoot?:string}) {
  const [reply, setReply] = useState<ChatMessage>();
  const [failed, fail] = useState(false);
  useEffect(() => {
    let active = true;
    void expandReply(msg).then(row=>{ if (active) setReply(row); }).catch(()=>{ if (active) fail(true); });
    return () => {active=false;};
  }, [msg]);
  return reply ? <MessageRow msg={reply} compact={compact} projectRoot={projectRoot} />
    : <div className="history-placeholder">{failed?'无法读取回复':'正在加载历史…'}</div>;
}

export const ChatView = memo(function ChatView({ messages: saved, session, compact, projectRoot, remote }: {
  messages: ChatMessage[]; session?: SessionSummary; compact?: boolean; projectRoot?: string; remote?:RemoteTurn;
}) {
  const messages = useMemo(() => {
    if (!remote) return saved;
    const rows = saved.at(-1)?.incomplete ? saved.slice(0,-1) : saved.slice();
    if (rows.at(-1)?.role !== 'user' || rows.at(-1)?.text !== remote.question) {
      rows.push({id:`${remote.id}-question`,role:'user',text:remote.question,time:''});
    }
    rows.push({id:remote.id,role:'assistant',text:remote.answer,time:'',streaming:true});
    return rows;
  },[saved,remote]);
  const rootRef = useRef<HTMLDivElement>(null);
  const cardMemory = useMemo(() => new Map<string, CardState>(), [session?.id, session?.agent]);
  const marker = messages[0]?.history?.count ? messages[0] : undefined;
  const older = marker?.history?.count ?? 0;
  const turns = useMemo(() => {
    const groups: ChatMessage[][] = [];
    for (const message of messages) {
      if (marker && message.history) continue;
      if (message.role === 'user' || !groups.length) groups.push([]);
      groups.at(-1)!.push(message);
    }
    return groups;
  }, [messages,marker]);
  const questions = useMemo(() => turns.map(turn => turn[0]), [turns]);
  const identity = turns[0]?.[0];
  const window = useConversationWindow(older+turns.length, identity);
  const cold = turns.findIndex(turn => !turn[0].history);
  const page = useHistoryPages(identity, window, older || (cold < 0 ? turns.length : cold), 20, async (start,end,signal) => {
    if (!session?.serverId) throw new Error('会话不存在');
    const detail = await API.session(session.serverId, session.agent,{limit:end-start,before:end,signal,generation:marker?.history?.generation});
    if (marker) return decodeRange(session,detail,marker,start,end,identity);
    return decodePage(session,detail,questions.slice(start,end));
  });
  const rows = (items:ChatMessage[]) => items.map(msg => msg.compressedText
    ? <ArchivedReply key={msg.id} msg={msg} compact={compact} projectRoot={projectRoot} />
    : <MessageRow key={msg.id} msg={msg}
    compact={compact} latest={msg === messages.at(-1)} projectRoot={projectRoot} />);
  return (
    <section className="view" ref={rootRef}>
      <SelectionActions root={rootRef} />
      <QuestionNav messages={questions} root={rootRef} jump={window.jump} marker={marker} session={session} />
      <div className="stream">
        <CardMemory.Provider value={cardMemory}>
          {window.render(index => index < older || turns[index-older][0].history ? page(index,rows) : rows(turns[index-older]))}
        </CardMemory.Provider>
        {remote && <div className="turn-activity">
          <div className="stopped" role="status">其他设备 · {remote.stage}
            <button className="btn" onClick={() => store.controlRemote('stop')}>停止执行</button>
          </div>
          {remote.coding_team && <CodingTeamActivity team={remote.coding_team} />}
          {!!remote.steps.length && <details><summary>工具调用 · {remote.steps.length}</summary>{remote.steps.join(' → ')}</details>}
          {remote.approvals.map(request => <ApprovalCard key={request.request_id} remote approval={decodeApproval(request)} />)}
        </div>}
      </div>
      {window.paused && <div className="jump-latest">
        <button className="icon-btn" aria-label="回到最新消息" title="回到最新消息" onClick={() => window.jump(-1)}><Icon name="i-chev-d" /></button>
      </div>}
    </section>
  );
});
