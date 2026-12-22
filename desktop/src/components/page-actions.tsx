import { createContext, useContext, useEffect, useRef, useState, type ReactNode } from 'react';
import { createPortal } from 'react-dom';
import { useMenuFocus } from './focus';
import { Icon } from './icons';

export const ActionSlot = createContext<HTMLDivElement | null>(null);

export function PageActions({ children }: { children: ReactNode }) {
  const slot = useContext(ActionSlot);
  return slot && createPortal(children, slot);
}

export function RefreshAction({ loading, refresh, label = '刷新' }: { loading: boolean; refresh: () => void; label?: string }) {
  return <button className="icon-btn" disabled={loading} title={label} aria-label={label} aria-busy={loading} onClick={refresh}>
    <Icon name="i-refresh" />
  </button>;
}

export function ActionMenu({ label, children }: { label: string; children: ReactNode }) {
  const [anchor, setAnchor] = useState<DOMRect | null>(null);
  const trigger = useRef<HTMLButtonElement>(null);
  const menu = useMenuFocus(!!anchor, () => setAnchor(null));
  useEffect(() => {
    if (!anchor) return;
    const dismiss = (event: Event) => {
      const current = trigger.current?.getBoundingClientRect();
      if (event.type === 'scroll' && current?.top === anchor.top && current.left === anchor.left) return;
      if (!(event.target instanceof Node && menu.current?.contains(event.target))) setAnchor(null);
    };
    window.addEventListener('resize', dismiss);
    window.addEventListener('scroll', dismiss, true);
    return () => {
      window.removeEventListener('resize', dismiss);
      window.removeEventListener('scroll', dismiss, true);
    };
  }, [anchor, menu]);
  const above = anchor && anchor.bottom > window.innerHeight - 200;
  return <>
    <button ref={trigger} className="icon-btn" data-tip={label} aria-label={label} aria-haspopup="menu" aria-expanded={!!anchor}
      onClick={event => {
        event.currentTarget.focus({preventScroll:true});
        setAnchor(anchor ? null : event.currentTarget.getBoundingClientRect());
      }}><Icon name="i-more" /></button>
    {anchor && createPortal(<div ref={menu} className="ctx-menu" role="menu" aria-label={label} tabIndex={-1}
      style={{ ...(anchor.right < 220 ? { left: Math.max(8, anchor.left) } : { right: Math.max(8, window.innerWidth - anchor.right) }), ...(above ? { bottom: window.innerHeight - anchor.top } : { top: anchor.bottom }) }}
      onClick={event => { if ((event.target as Element).closest('button')) setAnchor(null); }}>
      {children}
    </div>, document.body)}
  </>;
}
