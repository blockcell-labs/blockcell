import { useLayoutEffect, useRef, useState, type ReactNode } from 'react';

type Anchor = { index: number; inset: number };
const positions = new WeakMap<object, Anchor>();

function locate(offsets: number[], target: number) {
  let low = 0, high = offsets.length - 1;
  while (low < high) {
    const middle = Math.ceil((low + high) / 2);
    if (offsets[middle] <= target) low = middle;
    else high = middle - 1;
  }
  return Math.min(low, offsets.length - 2);
}

export function useConversationWindow(count: number, identity: object | undefined, visible = true) {
  const list = useRef<HTMLDivElement>(null);
  const heights = useRef(new Map<number, number>());
  const width = useRef(0);
  const anchor = useRef<Anchor | undefined>(undefined);
  const lastScrollTop = useRef(0);
  const [range, setRange] = useState({ start: Math.max(0, count - 12), end: count, top: 0, bottom: 0, paused: false });
  const controller = useRef<(index: number) => void>(() => {});
  const [pinned, pin] = useState<number>();
  const jump = (index: number) => controller.current(index);

  useLayoutEffect(() => {
    if (!visible || !list.current) return;
    anchor.current = identity && positions.get(identity);
    lastScrollTop.current = 0;
    heights.current.clear();
    const selection = () => {
      const selected = document.getSelection();
      const node = selected?.anchorNode;
      const turn = (node instanceof Element ? node : node?.parentElement)?.closest<HTMLElement>('[data-turn]');
      pin(turn && !selected?.isCollapsed && list.current?.contains(turn) ? Number(turn.dataset.turn) : undefined);
    };
    selection();
    document.addEventListener('selectionchange', selection);
    return () => {
      document.removeEventListener('selectionchange', selection);
      if (!identity) return;
      if (anchor.current) positions.set(identity, anchor.current);
      else positions.delete(identity);
    };
  }, [identity, visible]);

  useLayoutEffect(() => {
    const root = list.current;
    const pane = root?.closest<HTMLElement>('.pane-body, .kb-answers');
    if (!root || !pane || !visible) return;
    const offsets = [0];
    let frame = 0;
    const origin = () => root.getBoundingClientRect().top - pane.getBoundingClientRect().top + pane.scrollTop;
    function trackReadingPosition() {
      if (!pane || !count || offsets.length <= count) return;
      const movement = pane.scrollTop - lastScrollTop.current;
      const distance = pane.scrollHeight - pane.clientHeight - pane.scrollTop;
      if (distance <= 1 && movement >= 0) {
        anchor.current = undefined;
      } else if (movement < 0 || (anchor.current && movement > 0)) {
        const top = pane.scrollTop - origin();
        const index = locate(offsets, top);
        anchor.current = {index, inset: top - offsets[index]};
      }
      lastScrollTop.current = pane.scrollTop;
    }
    function measure() {
      if (!root || !pane || !pane.clientHeight) return;
      if (width.current !== root.clientWidth) {
        width.current = root.clientWidth;
        heights.current.clear();
      }
      for (const node of root.querySelectorAll<HTMLElement>(':scope > [data-turn]')) {
        heights.current.set(Number(node.dataset.turn), Math.max(1, node.getBoundingClientRect().height));
      }
      for (let index = 0; index < count; index++) offsets[index+1] = offsets[index] + (heights.current.get(index) ?? 220);
      if (pane.scrollTop < lastScrollTop.current && pane.scrollTop + pane.clientHeight < pane.scrollHeight - 1) {
        trackReadingPosition();
      }
      const current = anchor.current;
      const screen = pane.clientHeight;
      const top = current && current.index <= count ? offsets[current.index] + current.inset : offsets[count] - screen;
      const start = count ? Math.max(0, locate(offsets, top - screen * 2)) : 0;
      const end = count ? locate(offsets, top + screen * 3) + 1 : 0;
      const next = { start, end, top: offsets[start], bottom: offsets[count] - offsets[end], paused: !!current };
      if (range.start !== start || range.end !== end || range.top !== next.top || range.bottom !== next.bottom || range.paused !== next.paused) {
        setRange(next);
        return;
      }
      const desired = current ? Math.max(0, top + origin()) : pane.scrollHeight - screen;
      if (Math.abs(pane.scrollTop - desired) > 0.75) pane.scrollTop = desired;
      lastScrollTop.current = pane.scrollTop;
    }
    function scroll() {
      trackReadingPosition();
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(measure);
    }
    controller.current = index => {
      lastScrollTop.current = pane.scrollTop;
      anchor.current = index < 0 ? undefined : {index, inset: -14};
      measure();
    };
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(root);
    observer.observe(pane);
    for (const child of root.children) observer.observe(child);
    pane.addEventListener('scroll', scroll);
    return () => {
      cancelAnimationFrame(frame);
      observer.disconnect();
      pane.removeEventListener('scroll', scroll);
      controller.current = () => {};
    };
  });

  function render(row: (index: number) => ReactNode, tail?: ReactNode) {
    const rows = [];
    if (pinned !== undefined && pinned < count && (pinned < range.start || pinned >= range.end)) {
      let top = 0;
      for (let index = 0; index < pinned; index++) top += heights.current.get(index) ?? 220;
      rows.push(<div key={pinned} data-turn={pinned} style={{position:'absolute',top,left:0,right:0}}>{row(pinned)}</div>);
    }
    for (let index = range.start; index < Math.min(count, range.end); index++) {
      rows.push(<div key={index} data-turn={index}>{row(index)}</div>);
    }
    return <div ref={list} className="conversation-window" style={{paddingTop:range.top}}>
      {rows}{range.bottom > 0 && <div style={{height:range.bottom}} />}{tail}
    </div>;
  }
  return { ...range, pinned, jump, render };
}
