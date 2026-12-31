import { useLayoutEffect, useRef } from 'react';

const controls = 'button:not(:disabled), input:not(:disabled), textarea:not(:disabled), select:not(:disabled), a[href], [tabindex="0"]';

function available(root: HTMLElement) {
  return Array.from(root.querySelectorAll<HTMLElement>(controls)).filter(item =>
    item.tabIndex >= 0 && item.getClientRects().length > 0 && getComputedStyle(item).visibility !== 'hidden');
}

export function useDialogFocus(open: boolean, close: () => void) {
  const ref = useRef<HTMLDivElement>(null);
  const dismiss = useRef(close);
  dismiss.current = close;
  useLayoutEffect(() => {
    const root = ref.current;
    if (!open || !root) return;
    const previous = document.activeElement;
    const items = available(root);
    const first = items.find(item => item.hasAttribute('data-initial-focus')) ??
      items.find(item => !item.hasAttribute('data-skip-focus')) ?? items[0] ?? root;
    first.focus({ preventScroll: true });
    function onKey(event: KeyboardEvent) {
      if (event.isComposing || event.keyCode === 229 || !root) return;
      if (event.target instanceof Element && event.target.closest('.ui-options, [role="menu"]')) return;
      const dialogs = document.querySelectorAll('[aria-modal="true"]');
      if (dialogs[dialogs.length - 1] !== root) return;
      if (event.key === 'Escape') {
        event.preventDefault();
        event.stopImmediatePropagation();
        dismiss.current();
      } else if (event.key === 'Tab') {
        const targets = available(root);
        const index = targets.findIndex(item => item === document.activeElement);
        if (index < 0 || (event.shiftKey ? index === 0 : index === targets.length - 1)) {
          event.preventDefault();
          (targets[event.shiftKey ? targets.length - 1 : 0] ?? root).focus();
        }
      }
    }
    document.addEventListener('keydown', onKey, true);
    return () => {
      document.removeEventListener('keydown', onKey, true);
      if (previous instanceof HTMLElement && previous.isConnected) previous.focus({ preventScroll: true });
    };
  }, [open]);
  return ref;
}

export function useMenuFocus(open: boolean, close: () => void) {
  const ref = useRef<HTMLDivElement>(null);
  const dismiss = useRef(close);
  dismiss.current = close;
  useLayoutEffect(() => {
    const root = ref.current;
    if (!open || !root) return;
    const trigger = document.activeElement;
    const items = available(root);
    (items.find(item => item.getAttribute('aria-selected') === 'true') ?? items[0] ?? root).focus({preventScroll:true});
    const onKey = (event: KeyboardEvent) => {
      if (event.isComposing || event.keyCode === 229) return;
      if (event.key === 'Escape' || event.key === 'Tab') {
        if (event.key === 'Escape') event.preventDefault();
        event.stopPropagation();
        dismiss.current();
        if (trigger instanceof HTMLElement) trigger.focus({ preventScroll: true });
        return;
      }
      const options = available(root);
      const index = options.findIndex(item => item === document.activeElement);
      const positions: Record<string, number> = {
        ArrowDown: index + 1, ArrowUp: index - 1, Home: 0, End: options.length - 1,
      };
      if (options.length && Object.hasOwn(positions, event.key)) {
        event.preventDefault();
        options[(positions[event.key] + options.length) % options.length].focus();
      }
    };
    const outside = (event: Event) => {
      if (event.target instanceof Node && !root.contains(event.target) &&
          !(trigger instanceof HTMLElement && trigger.matches('[aria-haspopup]') && trigger.contains(event.target))) {
        dismiss.current();
      }
    };
    const hide = () => dismiss.current();
    window.addEventListener('blur', hide);
    window.addEventListener('resize', hide);
    document.addEventListener('desktop:close-menu', hide);
    root.addEventListener('keydown', onKey);
    document.addEventListener('pointerdown', outside, true);
    document.addEventListener('focusin', outside, true);
    return () => {
      window.removeEventListener('blur', hide);
      window.removeEventListener('resize', hide);
      document.removeEventListener('desktop:close-menu', hide);
      root.removeEventListener('keydown', onKey);
      document.removeEventListener('pointerdown', outside, true);
      document.removeEventListener('focusin', outside, true);
    };
  }, [open]);
  return ref;
}
