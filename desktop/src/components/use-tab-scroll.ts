import { useLayoutEffect, useRef } from 'react';

export function useTabScroll(active: string | undefined, count: number) {
  const ref = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const strip = ref.current;
    if (!strip || !count) return;
    function align() {
      if (!strip?.clientWidth) return;
      const max = strip.scrollWidth - strip.clientWidth;
      if (!max) {
        strip.scrollLeft = 0;
        return;
      }
      const selected = strip.querySelector(':scope > [aria-current=true], :scope > .selected');
      if (!selected) return;
      const bounds = strip.getBoundingClientRect();
      const tab = selected.getBoundingClientRect();
      const shift = tab.left < bounds.left || tab.width > bounds.width
        ? tab.left - bounds.left : Math.max(0, tab.right - bounds.right);
      strip.scrollLeft = Math.max(0, Math.min(max, strip.scrollLeft + shift));
    }
    align();
    const observer = new ResizeObserver(align);
    observer.observe(strip);
    return () => observer.disconnect();
  }, [active, count]);
  return ref;
}
