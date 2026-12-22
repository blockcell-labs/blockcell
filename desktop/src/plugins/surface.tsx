import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import { PluginBadge } from './plugin-icon';
import { store } from '../lib/store';
import { placePlugin, type InstalledPackage } from './packages';

export function PluginWorkspace({ ticket, item, ready }: { ticket: string; item: InstalledPackage; ready: boolean }) {
  const [elapsed, setElapsed] = useState(false);
  useEffect(() => {
    const timer = setTimeout(() => setElapsed(true), 250);
    return () => clearTimeout(timer);
  }, []);
  const [mounted, setMounted] = useState(false);
  const surface = useRef<HTMLDivElement>(null);
  const sequence = useRef(0);
  useLayoutEffect(() => {
    if (!ready || !elapsed) return;
    const node = surface.current!;
    let previous = '';
    let disposed = false;
    const layout = () => {
      const bounds = node.getBoundingClientRect();
      const blocked = document.querySelector('[aria-modal="true"], [role="menu"], .tray.show, .palette');
      const hidden = blocked || !innerWidth || !innerHeight || !bounds.width || !bounds.height;
      const rect = hidden ? [0, 0, 0, 0] : [bounds.left / innerWidth, bounds.top / innerHeight,
        bounds.width / innerWidth, bounds.height / innerHeight];
      const key = rect.join(':');
      if (previous === key || disposed) return;
      previous = key;
      const request = ++sequence.current;
      void placePlugin(ticket, { kind: 'frame', sequence: request, rect }).then(() => {
        if (!hidden && !disposed && request === sequence.current) {
          setMounted(true);
          store.pluginMounted(ticket);
        }
      }).catch(() => {
        if (disposed || request !== sequence.current || store.getSnapshot().pluginWorkspace?.ticket !== ticket) return;
        store.setView('plugins');
        store.toast('无法显示插件，请重新打开');
      });
    };
    const resize = new ResizeObserver(layout);
    const overlays = new MutationObserver(layout);
    resize.observe(node);
    overlays.observe(document.body, { childList: true, subtree: true, attributes: true, attributeFilter: ['aria-modal', 'role', 'class'] });
    window.addEventListener('resize', layout);
    layout();
    return () => {
      disposed = true;
      window.removeEventListener('resize', layout);
      overlays.disconnect();
      resize.disconnect();
    };
  }, [ticket, ready, elapsed]);
  return <div ref={surface} style={{ height: '100%' }}>
    {!mounted && <div className="plugin-loading" role="status" aria-busy="true">
      <PluginBadge manifest={item.manifest} size={48} />
      <strong>{item.manifest.name}</strong>
      <div role="progressbar" aria-label="加载插件" />
    </div>}
  </div>;
}
