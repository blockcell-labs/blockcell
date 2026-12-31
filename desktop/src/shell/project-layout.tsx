import { createContext, useContext, useEffect, useState } from 'react';
import { Icon } from '../components/icons';

function useScreen(query: string) {
  const [screen] = useState(() => window.matchMedia(query));
  const [matches, setMatches] = useState(screen.matches);
  useEffect(() => {
    const resize = () => setMatches(screen.matches);
    screen.addEventListener('change', resize);
    return () => screen.removeEventListener('change', resize);
  }, [screen]);
  return matches;
}

export function useSessionLayout(mode: 'project' | 'chat' | null, scope: string) {
  const [drawer, show] = useState(false);
  const compact = useScreen('(max-width: 900px)');
  const wide = useScreen('(min-width: 1280px)');
  const enabled = mode === 'project' || (mode === 'chat' && compact);
  const canPin = mode === 'project' && wide;
  const [preference, remember] = useState(() => {
    try { return localStorage.getItem('project-sessions-pinned') === 'true'; } catch { return false; }
  });
  const pinned = enabled && canPin && preference;
  const open = enabled && (drawer || pinned);
  function pin(value: boolean) {
    show(false);
    remember(value);
    try { localStorage.setItem('project-sessions-pinned', String(value)); } catch { return; }
  }
  function toggle() {
    if (pinned) pin(false);
    else show(value => !value);
  }
  useEffect(() => { show(false); }, [scope, enabled, canPin]);
  useEffect(() => {
    if (!enabled) return;
    function key(event: KeyboardEvent) {
      if (event.defaultPrevented || event.isComposing || document.querySelector('[aria-modal=true]')) return;
      if (event.key === 'Escape' && drawer && !document.querySelector('[role=menu],.agent-menu')) {
        event.preventDefault();
        show(false);
        document.querySelector<HTMLButtonElement>('.session-toggle')?.focus();
      }
      if ((event.metaKey || event.ctrlKey) && !event.altKey && !event.shiftKey && event.key.toLowerCase() === 'b') {
        if (!event.metaKey && (event.target as Element)?.closest('.xterm')) return;
        event.preventDefault();
        if (!event.repeat) toggle();
      }
    }
    function outside(event: PointerEvent) {
      if (!(event.target as Element).closest('.list,.session-toggle,.workbench-popup')) show(false);
    }
    document.addEventListener('keydown', key);
    if (drawer) document.addEventListener('pointerdown', outside, true);
    return () => {
      document.removeEventListener('keydown', key);
      document.removeEventListener('pointerdown', outside, true);
    };
  }, [enabled, pinned, drawer]);
  return { enabled, open, pinned, canPin, pin, toggle, dismiss: () => show(false) };
}

export const SessionLayout = createContext<ReturnType<typeof useSessionLayout> | null>(null);

export function SessionToggle() {
  const layout = useContext(SessionLayout);
  if (!layout?.enabled) return null;
  return <button className="icon-btn session-toggle" aria-label="切换最近会话" title="最近会话 ⌘B"
    aria-expanded={layout.open} aria-controls="session-list" onClick={layout.toggle}><Icon name="i-sidebar" /></button>;
}
