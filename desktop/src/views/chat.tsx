import { memo, useContext, useEffect, useLayoutEffect, useRef, useState, type RefObject } from 'react';
import { createPortal } from 'react-dom';
import { MessageComposer } from '../components/composer';
import { CopyButton, IconButton } from '../components/CopyButton';
import { MessageRow } from '../components/message';
import type { ChatMessage } from '../lib/types';

const PAGE_SIZE = 60;
const readingPositions = new WeakMap<ChatMessage, { start: number; top: number }>();

function QuestionNav({messages, root, jump}: {messages: ChatMessage[]; root: RefObject<HTMLDivElement | null>; jump: (index:number) => void}) {
  const [open, show] = useState(false);
  const [current, select] = useState('');
  const trigger = useRef<HTMLButtonElement>(null);
  const list = useRef<HTMLDivElement>(null);
  const questions = messages.flatMap((message,index) => message.role === 'user' && message.text.trim() ? [{message,index}] : []);
  useLayoutEffect(() => {
    if (!open || !root.current) return;
    const pane = root.current.closest('.pane-body')!;
    const nodes = root.current.querySelectorAll<HTMLElement>('[data-question]');
    const update = () => {
      const top = pane.getBoundingClientRect().top + 32;
      let low = 0, high = nodes.length;
      while (low < high) {
        const mid = Math.floor((low + high) / 2);
        if (nodes[mid].getBoundingClientRect().top <= top) low = mid + 1;
        else high = mid;
      }
      select(nodes[Math.max(0,low-1)]?.dataset.question ?? '');
    };
    update();
    pane.addEventListener('scroll', update);
    return () => pane.removeEventListener('scroll', update);
  }, [open, root, messages.length]);
  useLayoutEffect(() => {
    const active = list.current?.querySelector<HTMLElement>('[aria-current=true]');
    if (active && list.current) list.current.scrollTop = active.offsetTop - list.current.clientHeight / 2;
  }, [open,current]);
  if (questions.length <= 5) return null;
  return <div className="question-rail"><nav aria-label="对话问题" onMouseEnter={() => show(true)}
    onMouseLeave={event => { if (!event.currentTarget.contains(document.activeElement)) show(false); }}
    onBlur={event => { if (!event.currentTarget.contains(event.relatedTarget)) show(false); }}
    onKeyDown={event => { if (event.key === 'Escape') { trigger.current?.focus(); show(false); event.stopPropagation(); } }}>
    <button ref={trigger} aria-label="问题导航" aria-expanded={open} onFocus={() => show(true)} onClick={() => show(true)}><span /></button>
    {open && <div ref={list} className="question-list">
      {questions.map(({message,index}, order) => <button key={message.id} aria-current={current === message.id}
        onClick={() => { show(false); jump(index); }}><small>{order+1}</small><span>{message.text.slice(0,120)}</span></button>)}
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

export const ChatView = memo(function ChatView({ messages, compact, projectRoot }: { messages: ChatMessage[]; compact?: boolean; projectRoot?: string }) {
  const rootRef = useRef<HTMLDivElement>(null);
  const first = useRef(messages[0]);
  const [saved] = useState(() => readingPositions.get(first.current));
  const [start, setStart] = useState(() => saved?.start ?? Math.max(0, messages.length - PAGE_SIZE));
  const anchor = useRef<{ node: Element; top: number } | null>(null);
  const following = useRef(!saved);
  const [paused, setPaused] = useState(Boolean(saved));
  const visibleStart = useRef(start);
  const latest = messages.at(-1);
  const pending = useRef<string | null>(null);
  function locate() {
    const root = rootRef.current!;
    const pane = root.closest('.pane-body')!;
    const node = root.querySelector(`[data-question="${CSS.escape(pending.current!)}"]`);
    pending.current = null;
    if (node) pane.scrollTop += node.getBoundingClientRect().top - pane.getBoundingClientRect().top - 14;
  }
  function jump(index:number) {
    const pane = rootRef.current!.closest('.pane-body')!;
    following.current = index < 0;
    if (index < 0) { setPaused(false); pane.scrollTop = pane.scrollHeight; return; }
    pending.current = messages[index].id;
    if (index < start) setStart(Math.max(0,index - PAGE_SIZE + 1));
    else locate();
  }

  useLayoutEffect(() => {
    const root = rootRef.current!;
    const pane = root.closest('.pane-body')!;
    const onScroll = () => {
      following.current = pane.scrollHeight - pane.scrollTop - pane.clientHeight < 48;
      setPaused(!following.current);
    };
    const observer = new ResizeObserver(() => {
      if (following.current) pane.scrollTop = pane.scrollHeight;
      else onScroll();
    });
    pane.scrollTop = saved?.top ?? pane.scrollHeight;
    onScroll();
    pane.addEventListener('scroll', onScroll);
    observer.observe(root);
    observer.observe(pane);
    return () => {
      if (following.current) readingPositions.delete(first.current);
      else readingPositions.set(first.current, { start: visibleStart.current, top: pane.scrollTop });
      observer.disconnect();
      pane.removeEventListener('scroll', onScroll);
    };
  }, [saved]);

  useLayoutEffect(() => {
    visibleStart.current = start;
    if (pending.current) { locate(); return; }
    const previous = anchor.current;
    if (!previous) return;
    const pane = rootRef.current!.closest('.pane-body')!;
    pane.scrollTop += previous.node.getBoundingClientRect().top - previous.top;
    anchor.current = null;
  }, [start]);

  return (
    <section className="view" ref={rootRef}>
      <SelectionActions root={rootRef} />
      <QuestionNav messages={messages} root={rootRef} jump={jump} />
      <div className="stream">
        {start > 0 && (
          <button className="btn earlier" onClick={() => {
            const node = rootRef.current!.querySelector('.msg');
            if (node) anchor.current = { node, top: node.getBoundingClientRect().top };
            following.current = false;
            setStart(Math.max(0, start - PAGE_SIZE));
          }}>加载更早消息</button>
        )}
        {messages.slice(start).map((msg) => (
          <MessageRow key={msg.id} msg={msg} compact={compact} latest={msg === latest} projectRoot={projectRoot} />
        ))}
      </div>
      {paused && (
        <div className="jump-latest">
          <button className="btn primary" onClick={() => jump(-1)}>回到最新消息</button>
        </div>
      )}
    </section>
  );
});
