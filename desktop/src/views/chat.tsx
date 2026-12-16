import { memo, useContext, useEffect, useLayoutEffect, useRef, useState, type RefObject } from 'react';
import { createPortal } from 'react-dom';
import { MessageComposer } from '../components/composer';
import { CopyButton, IconButton } from '../components/CopyButton';
import { MessageRow } from '../components/message';
import type { ChatMessage } from '../lib/types';

const PAGE_SIZE = 60;
const readingPositions = new WeakMap<ChatMessage, { start: number; top: number }>();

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
  let latest: ChatMessage | undefined;
  for (let index = messages.length - 1; index >= start; index--) {
    const message = messages[index];
    if (message.role === 'assistant' && message.text.trim() && !message.streaming) { latest = message; break; }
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
    const previous = anchor.current;
    if (!previous) return;
    const pane = rootRef.current!.closest('.pane-body')!;
    pane.scrollTop += previous.node.getBoundingClientRect().top - previous.top;
    anchor.current = null;
  }, [start]);

  return (
    <section className="view" ref={rootRef}>
      <SelectionActions root={rootRef} />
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
          <button className="btn primary" onClick={() => {
            const pane = rootRef.current!.closest('.pane-body')!;
            following.current = true;
            setPaused(false);
            pane.scrollTop = pane.scrollHeight;
          }}>回到最新消息</button>
        </div>
      )}
    </section>
  );
});
