import { memo, useLayoutEffect, useRef, useState } from 'react';
import { MessageRow } from '../components/message';
import type { ChatMessage } from '../lib/types';

const PAGE_SIZE = 60;
const readingPositions = new WeakMap<ChatMessage, { start: number; top: number }>();

export const ChatView = memo(function ChatView({ messages }: { messages: ChatMessage[] }) {
  const rootRef = useRef<HTMLDivElement>(null);
  const first = useRef(messages[0]);
  const [saved] = useState(() => readingPositions.get(first.current));
  const [start, setStart] = useState(() => saved?.start ?? Math.max(0, messages.length - PAGE_SIZE));
  const anchor = useRef<{ node: Element; top: number } | null>(null);
  const following = useRef(!saved);
  const [paused, setPaused] = useState(Boolean(saved));
  const visibleStart = useRef(start);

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
      <div className="stream">
        {start > 0 && (
          <button className="btn earlier" onClick={() => {
            const node = rootRef.current!.querySelector('.msg')!;
            anchor.current = { node, top: node.getBoundingClientRect().top };
            following.current = false;
            setStart(Math.max(0, start - PAGE_SIZE));
          }}>加载更早消息</button>
        )}
        {messages.slice(start).map((msg) => (
          <MessageRow key={msg.id} msg={msg} />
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
