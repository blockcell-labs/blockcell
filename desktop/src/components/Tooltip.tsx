import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import { createPortal } from 'react-dom';

export function Tooltip() {
  const [anchor, show] = useState<HTMLElement>();
  const tip = useRef<HTMLDivElement>(null);
  useEffect(() => {
    let target: HTMLElement | undefined;
    let timer: number | undefined;
    let last = -Infinity;
    let visible = false;
    function hide() {
      clearTimeout(timer);
      if (visible) last = performance.now();
      visible = false;
      target = undefined;
      show(undefined);
    }
    function enter(event: Event) {
      const button = event.target instanceof Element && event.target.closest<HTMLElement>('[data-tip]');
      if (!button || button === target || button.matches('[aria-expanded=true]')) return;
      if (button.matches(':disabled') && !button.closest('.titlebar')) return;
      const keyboard = event.type === 'focusin';
      if (keyboard && !button.matches(':focus-visible')) return;
      hide();
      target = button;
      timer = window.setTimeout(() => {
        if (!button.isConnected || button.matches('[aria-expanded=true]')) return;
        visible = true;
        show(button);
      }, keyboard || performance.now() - last < 240 ? 0 : 350);
    }
    function leave(event: MouseEvent | FocusEvent) {
      if (target && event.target instanceof Node && target.contains(event.target) &&
          !(event.relatedTarget instanceof Node && target.contains(event.relatedTarget))) hide();
    }
    document.addEventListener('mouseover', enter);
    document.addEventListener('mouseout', leave);
    document.addEventListener('focusin', enter);
    document.addEventListener('focusout', leave);
    function onScroll(event: Event) {
      if (!target || (event.target instanceof Element && !event.target.contains(target))) return;
      if (!visible && target.matches(':hover,:focus-visible')) return;
      hide();
    }
    window.addEventListener('scroll', onScroll, true);
    const stops = ['pointerdown', 'keydown', 'resize', 'blur'];
    stops.forEach(type => window.addEventListener(type, hide, true));
    return () => {
      clearTimeout(timer);
      document.removeEventListener('mouseover', enter);
      document.removeEventListener('mouseout', leave);
      document.removeEventListener('focusin', enter);
      document.removeEventListener('focusout', leave);
      window.removeEventListener('scroll', onScroll, true);
      stops.forEach(type => window.removeEventListener(type, hide, true));
    };
  }, []);
  useLayoutEffect(() => {
    const node = tip.current;
    if (!anchor || !node) return;
    function position() {
      if (!anchor!.isConnected) return show(undefined);
      const rect = anchor!.getBoundingClientRect();
      node!.textContent = anchor!.dataset.tip ?? '';
      if (anchor!.closest('[data-tip-inline]')) {
        const left = rect.left - node!.offsetWidth - 6;
        node!.style.left = `${left >= 6 ? left : rect.right + 6}px`;
        node!.style.top = `${rect.top + (rect.height - node!.offsetHeight) / 2}px`;
        return;
      }
      node!.style.left = `${Math.max(6, Math.min(innerWidth - node!.offsetWidth - 6, rect.left + (rect.width - node!.offsetWidth) / 2))}px`;
      node!.style.top = `${rect.top > node!.offsetHeight + 10 ? rect.top - node!.offsetHeight - 6 : rect.bottom + 6}px`;
    }
    position();
    const changes = new MutationObserver(position);
    changes.observe(anchor, { attributes: true, attributeFilter: ['data-tip'] });
    const resize = new ResizeObserver(() => { if (!anchor.getClientRects().length) show(undefined); });
    resize.observe(anchor);
    return () => { changes.disconnect(); resize.disconnect(); };
  }, [anchor]);
  return anchor && createPortal(<div role="tooltip" className="ui-tooltip" ref={tip} />, document.body);
}
