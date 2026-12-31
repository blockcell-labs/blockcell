import { cloneElement, useLayoutEffect, useRef, useState, type HTMLAttributes, type ReactElement, type ReactNode } from 'react';
import { createPortal } from 'react-dom';
import { copyText } from '../lib/clipboard';
import { saveToLibrary } from '../lib/knowledge';
import { store } from '../lib/store';
import { useMenuFocus } from './focus';

export type Point = { x: number; y: number };
export type Action = [label: string, run: () => void, disabled?: boolean, danger?: boolean] | false | undefined;

function editing(target: Element) {
  return target instanceof HTMLTextAreaElement || (target instanceof HTMLElement && target.isContentEditable) ||
    (target instanceof HTMLInputElement && /^(text|search|email|password|url|tel|number)$/.test(target.type));
}

export function selectedText(target: Element) {
  const selection = document.getSelection();
  if (!selection?.rangeCount || selection.isCollapsed) return '';
  const range = selection.getRangeAt(0);
  const common = range.commonAncestorContainer;
  const container = common instanceof Element ? common : common.parentElement;
  if (!container?.contains(target) || !range.intersectsNode(target)) return '';
  return selection.toString();
}

export function useDesktopMenus(scope: string, quote?: (text: string) => void) {
  const [selection, show] = useState<{ point: Point; text: string; chat: boolean }>();
  useLayoutEffect(() => {
    const handle = (event: MouseEvent) => {
      const target = event.target;
      if (event.defaultPrevented || !(target instanceof Element) || editing(target)) return;
      event.preventDefault();
      if (target.closest('button, select, input, [role="menu"], [role="switch"]')) return;
      const text = selectedText(target);
      if (text) show({ point: { x: event.clientX, y: event.clientY }, text, chat: !!target.closest('.msg') });
    };
    document.addEventListener('contextmenu', handle);
    return () => document.removeEventListener('contextmenu', handle);
  }, []);
  useLayoutEffect(() => {
    document.dispatchEvent(new Event('desktop:close-menu'));
  }, [scope]);
  return selection && <Popup label="选中文字" point={selection.point} close={() => show(undefined)} items={[
    ['复制', () => void copyText(selection.text, '选中文字')],
    selection.chat && !!quote && ['引用到对话', () => quote(selection.text)],
    selection.chat && ['保存到知识库', () => saveToLibrary({ agent: store.getSnapshot().agentId, name: '对话摘录.md', text: selection.text })],
  ]} />;
}

type MenuContent = { label?: string; items?: Action[]; menu?: ReactNode };

export function ContextTarget({ children, ...content }: MenuContent & { children: ReactElement<HTMLAttributes<HTMLElement>> }) {
  const [point, setPoint] = useState<Point>();
  if (!content.items && !content.menu) return children;
  return <>{cloneElement(children, {
    onContextMenu(event) {
      children.props.onContextMenu?.(event);
      const target = event.target as Element;
      if (event.defaultPrevented || editing(target) || selectedText(target)) return;
      const control = target.closest('button, a, input, select, summary, [role="switch"], [role="menu"]');
      if (control && control !== event.currentTarget && !control.hasAttribute('data-context-target')) return;
      event.preventDefault();
      event.stopPropagation();
      setPoint({ x: event.clientX, y: event.clientY });
    },
  })}{point && <Popup {...content} point={point} close={() => setPoint(undefined)} />}</>;
}

export function Popup({ point, items, menu, label, close }: MenuContent & { point: Point; close: () => void }) {
  const popup = useMenuFocus(true, close);
  const dismiss = useRef(close);
  dismiss.current = close;
  useLayoutEffect(() => {
    const root = popup.current!;
    const position = () => {
      root.style.left = `${Math.max(6, Math.min(point.x, innerWidth - root.offsetWidth - 8))}px`;
      root.style.top = `${Math.max(6, Math.min(point.y, innerHeight - root.offsetHeight - 8))}px`;
    };
    position();
    const resize = new ResizeObserver(position);
    resize.observe(root);
    const hide = (event: Event) => {
      if (event.target instanceof Node && root.contains(event.target)) return;
      dismiss.current();
    };
    window.addEventListener('scroll', hide, true);
    return () => {
      resize.disconnect();
      window.removeEventListener('scroll', hide, true);
    };
  }, [point, popup]);
  return createPortal(<div ref={popup} className="ctx-menu workbench-popup" role="menu" aria-label={label} tabIndex={-1}
    onClick={event => {
      event.stopPropagation();
      if ((event.target as Element).closest('button:enabled')) close();
    }}>
    {items?.map(item => item && <button key={item[0]} type="button" role="menuitem" disabled={item[2]}
      className={item[3] ? 'danger' : undefined} onClick={() => item[1]()}>{item[0]}</button>)}
    {menu}
  </div>, document.body);
}
