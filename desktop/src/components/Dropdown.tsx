import { useId, useLayoutEffect, useRef, useState, type ReactNode } from 'react';
import { createPortal } from 'react-dom';
import { Icon, type IconName } from './icons';

type Item = { value: string; label: string; disabled?: boolean; detail?: string; group?: string; warning?: boolean; icon?: IconName; iconColor?: string; badge?: ReactNode; searchText?: string };

export function Dropdown({ label, placeholder, items, value, disabled, choose, searchable, variant = 'compact', className = '', icon, title, caption }: {
  searchable?: boolean;
  variant?: 'compact' | 'standard' | 'ghost'; className?: string; icon?: IconName; title?: string; caption?: string;
  label: string; placeholder?: string; items: Item[]; value?: string; disabled?: boolean; choose: (value: string) => void;
}) {
  const id = useId();
  const trigger = useRef<HTMLButtonElement>(null);
  const popup = useRef<HTMLDivElement>(null);
  const [open, show] = useState(false);
  const [query, search] = useState('');
  const selected = items.find(item => item.value === value);
  const filtered = items.filter(item => `${item.label} ${item.detail ?? ''} ${item.searchText ?? ''}`.toLowerCase().includes(query.trim().toLowerCase()));
  const available = !disabled && items.some(item => !item.disabled);
  useLayoutEffect(() => {
    if (!open || !available) { search(''); if (!available) show(false); return; }
    const anchor = trigger.current!, menu = popup.current!;
    const rect = anchor.getBoundingClientRect();
    menu.style.minWidth = `${Math.min(window.innerWidth - 16, Math.max(rect.width, searchable ? 216 : 154))}px`;
    const below = window.innerHeight - rect.bottom - 12;
    const above = rect.top - 12;
    const upwards = below < menu.offsetHeight && above > below;
    menu.style.maxHeight = `${Math.min(320, upwards ? above : below)}px`;
    if (searchable || menu.querySelector('button > small')) menu.style.width = `${menu.offsetWidth}px`;
    menu.style.left = `${Math.max(8, Math.min(rect.left, window.innerWidth - menu.offsetWidth - 8))}px`;
    if (upwards) menu.style.bottom = `${window.innerHeight - rect.top + 4}px`;
    else menu.style.top = `${rect.bottom + 4}px`;
    const first = menu.querySelector<HTMLButtonElement>('button[aria-current=true]:enabled') ?? menu.querySelector<HTMLButtonElement>('button:enabled');
    const input = menu.querySelector('input');
    (input ?? first)?.focus({ preventScroll: true });
    if (first && first.offsetTop + first.offsetHeight > menu.clientHeight) {
      menu.scrollTop = first.offsetTop - (input?.offsetHeight ?? 0) - 6;
    }
    const close = () => show(false);
    function outside(event: Event) {
      if (event.type === 'scroll') {
        const current = anchor.getBoundingClientRect();
        if (current.top === rect.top && current.left === rect.left) return;
      }
      if (!anchor.contains(event.target as Node) && !menu.contains(event.target as Node)) close();
    }
    document.addEventListener('pointerdown', outside, true);
    document.addEventListener('focusin', outside);
    document.addEventListener('scroll', outside, true);
    window.addEventListener('resize', close);
    return () => {
      document.removeEventListener('pointerdown', outside, true);
      document.removeEventListener('focusin', outside);
      document.removeEventListener('scroll', outside, true);
      window.removeEventListener('resize', close);
    };
  }, [open, available, searchable]);
  function dismiss() { show(false); trigger.current?.focus({ preventScroll: true }); }
  return <>
    <button type="button" className={`ui-select ui-${variant} ${variant === 'compact' ? 'project-dropdown' : ''} ${className}`} ref={trigger} disabled={!available} aria-label={label} title={title ?? selected?.label ?? label}
      aria-haspopup="menu" aria-expanded={open && available} aria-controls={open ? id : undefined} onClick={() => show(!open)}
      onKeyDown={event => { if (['ArrowDown', 'ArrowUp'].includes(event.key)) { event.preventDefault(); show(true); } }}>
      {icon && <Icon name={icon} />}<span>{caption ?? selected?.label ?? placeholder ?? label}</span><Icon name="i-chev-d" />
    </button>
    {open && available && createPortal(<div id={id} role="menu" aria-label={label} className="ui-options" ref={popup} onKeyDown={event => {
      if (event.nativeEvent.isComposing) return;
      if (event.key === 'Tab') { dismiss(); return; }
      if (event.target instanceof HTMLInputElement && event.key === 'Enter') {
        event.preventDefault(); event.stopPropagation(); popup.current?.querySelector<HTMLButtonElement>('button:enabled')?.click(); return;
      }
      if (event.target instanceof HTMLInputElement && !['Escape','ArrowDown','ArrowUp'].includes(event.key)) return;
      if (!['Escape','ArrowDown','ArrowUp','Home','End'].includes(event.key)) return;
      event.preventDefault(); event.stopPropagation();
      if (event.key === 'Escape') return dismiss();
      const buttons = Array.from(event.currentTarget.querySelectorAll<HTMLButtonElement>('button:enabled'));
      const index = buttons.indexOf(document.activeElement as HTMLButtonElement);
      if (!buttons.length) return;
      const next = event.key === 'Home' ? 0 : event.key === 'End' || (event.key === 'ArrowUp' && index < 0) ? buttons.length - 1 : (index + (event.key === 'ArrowUp' ? -1 : 1) + buttons.length) % buttons.length;
      buttons[next]?.focus();
    }}>{searchable && <input type="search" aria-label={`搜索${label}`} placeholder={`搜索${label}…`} value={query} onChange={event => { search(event.target.value); popup.current!.scrollTop = 0; }} />}
    {!filtered.length && <div className="ui-empty">没有匹配项</div>}
    {filtered.map((item, index) => <div key={item.value} role="none">
      {item.group && item.group !== filtered[index - 1]?.group && <div className="ui-group">{item.group}</div>}
      <button type="button" role="menuitem" aria-label={item.label} tabIndex={-1} aria-current={value === item.value} disabled={item.disabled} data-warning={item.warning}
        title={item.label} onClick={() => { dismiss(); choose(item.value); }}>{item.icon && <Icon name={item.icon} style={{color:item.iconColor}} />}<span>{item.label}{item.detail && <small>{item.detail}</small>}</span>{item.badge && <small>{item.badge}</small>}{value === item.value && <Icon name="i-check" />}</button>
    </div>)}</div>, document.body)}
  </>;
}
