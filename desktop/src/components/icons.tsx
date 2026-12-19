/**
 * 图标 sprite。全部为本地内联 SVG：桌面端不引用 webui 的图标资源。
 * 用法：<Icon name="i-cell" />（尺寸由 CSS 的 .ico 控制，可再传 style 覆盖）。
 */
import type { CSSProperties } from 'react';

export type IconName =
  | 'i-cell'
  | 'i-chat'
  | 'i-tasks'
  | 'i-dash'
  | 'i-dna'
  | 'i-mem'
  | 'i-book'
  | 'i-skill'
  | 'i-files'
  | 'i-clock'
  | 'i-bell'
  | 'i-radio'
  | 'i-settings'
  | 'i-search'
  | 'i-plus'
  | 'i-chev-d'
  | 'i-chev-r'
  | 'i-send'
  | 'i-clip'
  | 'i-shield'
  | 'i-check'
  | 'i-x'
  | 'i-play'
  | 'i-stop'
  | 'i-term'
  | 'i-cpu'
  | 'i-spark'
  | 'i-ext'
  | 'i-moon'
  | 'i-sun'
  | 'i-cmd'
  | 'i-file'
  | 'i-folder'
  | 'i-folder-plus'
  | 'i-import'
  | 'i-trash'
  | 'i-undo'
  | 'i-folder-open'
  | 'i-refresh'
  | 'i-zap'
  | 'i-branch'
  | 'i-more'
  | 'i-up'
  | 'i-dn'
  | 'i-eye'
  | 'i-expand'
  | 'i-restore'
  | 'i-sidebar'
  | 'i-download'
  | 'i-copy'
  | 'i-edit'
  | 'i-quote'
  | 'i-tray'
  | 'i-key'
  | 'i-pin'
  | 'i-doc'
  | 'i-sheet'
  | 'i-code'
  | 'i-globe'
  | 'i-mail'
  | 'i-db'
  | 'i-img';

const PATHS: Record<string, string> = {
  'i-chat': '<path d="M21 14.5a2.5 2.5 0 0 1-2.5 2.5H8l-4 3.5V5.5A2.5 2.5 0 0 1 6.5 3h12A2.5 2.5 0 0 1 21 5.5z"/>',
  'i-tasks': '<path d="M9 11l3 3 8-8"/><path d="M20 12v7a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h9"/>',
  'i-dash':
    '<rect x="3" y="3" width="7" height="9" rx="1.5"/><rect x="14" y="3" width="7" height="5" rx="1.5"/><rect x="14" y="12" width="7" height="9" rx="1.5"/><rect x="3" y="16" width="7" height="5" rx="1.5"/>',
  'i-dna': '<path d="M5 3c0 6 14 6 14 12s-14 6-14 6"/><path d="M19 3c0 6-14 6-14 12s14 6 14 6"/><path d="M7 7h10M7 17h10M9 12h6"/>',
  'i-book': '<path d="M12 6Q7 3 2 5v14q5-2 10 1 5-3 10-1V5q-5-2-10 1v14"/>',
  'i-mem':
    '<ellipse cx="12" cy="5.5" rx="8" ry="3"/><path d="M4 5.5v6c0 1.7 3.6 3 8 3s8-1.3 8-3v-6"/><path d="M4 11.5v6c0 1.7 3.6 3 8 3s8-1.3 8-3v-6"/>',
  'i-skill':
    '<path d="M10 4a2 2 0 1 1 4 0v1h3.5a1.5 1.5 0 0 1 1.5 1.5V10h1a2 2 0 1 1 0 4h-1v3.5a1.5 1.5 0 0 1-1.5 1.5H14v-1a2 2 0 1 0-4 0v1H6.5A1.5 1.5 0 0 1 5 17.5V14H4a2 2 0 1 1 0-4h1V6.5A1.5 1.5 0 0 1 6.5 5H10z"/>',
  'i-files':
    '<path d="M3 7.5A1.5 1.5 0 0 1 4.5 6h4l2 2.5h9A1.5 1.5 0 0 1 21 10v8a1.5 1.5 0 0 1-1.5 1.5h-15A1.5 1.5 0 0 1 3 18z"/>',
  'i-clock': '<circle cx="12" cy="12" r="9"/><path d="M12 7v5l3.2 2"/>',
  'i-bell': '<path d="M18 9a6 6 0 1 0-12 0c0 5-2 6-2 6h16s-2-1-2-6"/><path d="M10.3 20a2 2 0 0 0 3.4 0"/>',
  'i-radio':
    '<circle cx="12" cy="12" r="2"/><path d="M7.8 7.8a6 6 0 0 0 0 8.4M16.2 7.8a6 6 0 0 1 0 8.4"/><path d="M4.9 4.9a10 10 0 0 0 0 14.2M19.1 4.9a10 10 0 0 1 0 14.2"/>',
  'i-settings':
    '<path d="M4 6h9M17 6h3M4 12h3M11 12h9M4 18h11M19 18h1"/><circle cx="15" cy="6" r="2"/><circle cx="9" cy="12" r="2"/><circle cx="17" cy="18" r="2"/>',
  'i-search': '<circle cx="11" cy="11" r="7"/><path d="M16.5 16.5L21 21"/>',
  'i-plus': '<path d="M12 5v14M5 12h14"/>',
  'i-folder-plus': '<path d="M3 6a2 2 0 0 1 2-2h5l2 3h7a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2zM12 10.5v6M9 13.5h6"/>',
  'i-import': '<path d="M12 16V3M7 8l5-5 5 5M4 15v4a1 1 0 0 0 1 1h14a1 1 0 0 0 1-1v-4"/>',
  'i-trash': '<path d="M3 6h18M9 6V3h6v3M5 6l1 14a1 1 0 0 0 1 1h10a1 1 0 0 0 1-1l1-14M10 10v7m4-7v7"/>',
  'i-undo': '<path d="M9 4 4 9l5 5M4 9h10a6 6 0 0 1 0 12h-2"/>',
  'i-chev-d': '<path d="M6 9l6 6 6-6"/>',
  'i-chev-r': '<path d="M9 6l6 6-6 6"/>',
  'i-send': '<path d="M21 3L10.5 13.5"/><path d="M21 3l-6.5 18-4-7.5L3 9.5z"/>',
  'i-clip':
    '<path d="M20.5 11.5l-8.4 8.4a5 5 0 0 1-7.1-7.1l8.5-8.5a3.4 3.4 0 0 1 4.8 4.8l-8.4 8.4a1.8 1.8 0 0 1-2.5-2.5l7.7-7.7"/>',
  'i-shield': '<path d="M12 3l7 3v5.5c0 4.6-3 8.4-7 9.5-4-1.1-7-4.9-7-9.5V6z"/><path d="M9.2 12.2l2 2 3.6-3.8"/>',
  'i-check': '<path d="M20 6L9 17l-5-5"/>',
  'i-x': '<path d="M18 6L6 18M6 6l12 12"/>',
  'i-play': '<path d="M8 5.5v13l11-6.5z"/>',
  'i-stop': '<rect x="6.5" y="6.5" width="11" height="11" rx="2"/>',
  'i-term':
    '<path d="M4 5h16a1 1 0 0 1 1 1v12a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1V6a1 1 0 0 1 1-1z"/><path d="M7.5 9.5l2.5 2.5-2.5 2.5M12.5 15H16"/>',
  'i-cpu':
    '<rect x="7" y="7" width="10" height="10" rx="2"/><path d="M10 3v2M14 3v2M10 19v2M14 19v2M3 10h2M3 14h2M19 10h2M19 14h2"/>',
  'i-spark': '<path d="M12 3l1.9 5.1L19 10l-5.1 1.9L12 17l-1.9-5.1L5 10l5.1-1.9z"/><path d="M18.5 15.5l.8 2.2 2.2.8-2.2.8-.8 2.2-.8-2.2-2.2-.8 2.2-.8z"/>',
  'i-ext': '<path d="M14 4h6v6"/><path d="M20 4l-8.5 8.5"/><path d="M18 14v4.5A1.5 1.5 0 0 1 16.5 20h-11A1.5 1.5 0 0 1 4 18.5v-11A1.5 1.5 0 0 1 5.5 6H10"/>',
  'i-moon': '<path d="M20 14.5A8.5 8.5 0 0 1 9.5 4a8.5 8.5 0 1 0 10.5 10.5z"/>',
  'i-sun': '<circle cx="12" cy="12" r="4"/><path d="M12 2v2M12 20v2M2 12h2M20 12h2M4.9 4.9l1.4 1.4M17.7 17.7l1.4 1.4M19.1 4.9l-1.4 1.4M6.3 17.7l-1.4 1.4"/>',
  'i-cmd':
    '<path d="M9 6.5A2.5 2.5 0 1 0 6.5 9H9zM9 9h6M9 15h6M15 6.5A2.5 2.5 0 1 1 17.5 9H15zM15 17.5A2.5 2.5 0 1 0 17.5 15H15zM9 17.5A2.5 2.5 0 1 1 6.5 15H9z"/><path d="M9 9v6M15 9v6"/>',
  'i-file': '<path d="M14 3H7a1.5 1.5 0 0 0-1.5 1.5v15A1.5 1.5 0 0 0 7 21h10a1.5 1.5 0 0 0 1.5-1.5V7.5z"/><path d="M14 3v4.5h4.5"/>',
  'i-folder': '<path d="M3 7.5A1.5 1.5 0 0 1 4.5 6h4l2 2.5h9A1.5 1.5 0 0 1 21 10v8a1.5 1.5 0 0 1-1.5 1.5h-15A1.5 1.5 0 0 1 3 18z"/>',
  'i-folder-open': '<path d="M3 18V6a1 1 0 0 1 1-1h5l2 2h8a1 1 0 0 1 1 1v2M3 18l3-7h16l-3 8H4z"/>',
  'i-refresh': '<path d="M20 12a8 8 0 1 1-2.3-5.7"/><path d="M20 4v4.5h-4.5"/>',
  'i-zap': '<path d="M13 2L5 13h5l-1 9 8-11h-5z"/>',
  'i-branch': '<circle cx="6" cy="5" r="2.2"/><circle cx="6" cy="19" r="2.2"/><circle cx="18" cy="12" r="2.2"/><path d="M6 7.2v9.6M8.2 12h7.6"/>',
  'i-expand': '<path d="M4 10V4h6m4 0h6v6m0 4v6h-6m-4 0H4v-6"/>',
  'i-restore': '<path d="M4 9h5V4m6 0v5h5m0 6h-5v5m-6 0v-5H4"/>',
  'i-sidebar': '<rect x="3" y="4" width="18" height="16" rx="3"/><path d="M15 4v16"/>',
  'i-download': '<path d="M12 3v12m-5-5 5 5 5-5M4 16v4h16v-4"/>',
  'i-copy': '<rect x="8" y="8" width="13" height="13" rx="2"/><path d="M15 5V3H3v12h2"/>',
  'i-edit': '<path d="m4 16 12-12a2.8 2.8 0 0 1 4 4L8 20l-5 1zM14 6l4 4"/>',
  'i-quote': '<path d="M10 6H4v7h6v-3c0 5-1 7-5 9M21 6h-6v7h6v-3c0 5-1 7-5 9"/>',
  'i-more': '<circle cx="5" cy="12" r="1.4"/><circle cx="12" cy="12" r="1.4"/><circle cx="19" cy="12" r="1.4"/>',
  'i-up': '<path d="M12 19V5M6 11l6-6 6 6"/>',
  'i-dn': '<path d="M12 5v14M6 13l6 6 6-6"/>',
  'i-eye': '<path d="M2.5 12S6 5.5 12 5.5 21.5 12 21.5 12 18 18.5 12 18.5 2.5 12 2.5 12z"/><circle cx="12" cy="12" r="2.8"/>',
  'i-tray':
    '<path d="M4 13h4l1.5 3h5L16 13h4"/><path d="M4 13l2.2-7.3A1.5 1.5 0 0 1 7.6 4.6h8.8a1.5 1.5 0 0 1 1.4 1.1L20 13v5a1.5 1.5 0 0 1-1.5 1.5h-13A1.5 1.5 0 0 1 4 18z"/>',
  'i-key': '<circle cx="8" cy="15" r="3.5"/><path d="M10.8 12.8L20 3.6M17 6.5l2 2M14.5 9l2 2"/>',
  'i-pin': '<path d="M9 3h6l-1 6 3.5 3.5v1.5H6.5v-1.5L10 9z"/><path d="M12 14v7"/>',
  'i-doc': '<path d="M14 3H7a1.5 1.5 0 0 0-1.5 1.5v15A1.5 1.5 0 0 0 7 21h10a1.5 1.5 0 0 0 1.5-1.5V7.5z"/><path d="M14 3v4.5h4.5M9 13h6M9 16.5h4"/>',
  'i-sheet': '<rect x="3.5" y="4" width="17" height="16" rx="2"/><path d="M3.5 9h17M3.5 14.5h17M9.5 9v11"/>',
  'i-code': '<path d="M8.5 8L4 12l4.5 4M15.5 8L20 12l-4.5 4M13.5 5.5l-3 13"/>',
  'i-globe': '<circle cx="12" cy="12" r="9"/><path d="M3 12h18M12 3c2.5 2.4 3.8 5.6 3.8 9s-1.3 6.6-3.8 9c-2.5-2.4-3.8-5.6-3.8-9S9.5 5.4 12 3z"/>',
  'i-mail': '<rect x="3" y="5.5" width="18" height="13" rx="2"/><path d="M3.6 6.6L12 13l8.4-6.4"/>',
  'i-db': '<ellipse cx="12" cy="5.5" rx="8" ry="3"/><path d="M4 5.5v13c0 1.7 3.6 3 8 3s8-1.3 8-3v-13"/><path d="M4 12c0 1.7 3.6 3 8 3s8-1.3 8-3"/>',
  'i-img': '<rect x="3" y="4.5" width="18" height="15" rx="2"/><circle cx="8.5" cy="10" r="1.6"/><path d="M3.5 17l5-4.5 4 3.5 3-2.5 5 4"/>',
};

export function Icon({
  name,
  className = 'ico',
  style,
}: {
  name: IconName;
  className?: string;
  style?: CSSProperties;
}) {
  if (name === 'i-cell') {
    return <img className={className} style={style} src="/favicon.svg" alt="" draggable={false} />;
  }
  return (
    <svg className={className} style={style} aria-hidden="true">
      <use href={`#${name}`} />
    </svg>
  );
}

/** 挂在 <body> 上的隐藏 sprite，只渲染一次。 */
export function IconSprite() {
  return (
    <svg width="0" height="0" style={{ position: 'absolute' }} aria-hidden="true">
      {Object.entries(PATHS).map(([id, d]) => (
        <symbol key={id} id={id} viewBox="0 0 24 24" dangerouslySetInnerHTML={{ __html: d }} />
      ))}
    </svg>
  );
}
