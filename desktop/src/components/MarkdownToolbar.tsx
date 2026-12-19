import { useEffect, useLayoutEffect, useRef, useState, type RefObject } from 'react';
import { activeFormats, formatMarkdown, type Format } from '../lib/markdown-edit';
import { Icon } from './icons';
import './markdown-toolbar.css';

const tools = [
  ['bold','加粗','M6 4h7a4 4 0 0 1 0 8H6z M6 12h8a4 4 0 0 1 0 8H6z'],
  ['italic','斜体','M10 4h9M5 20h9M15 4 9 20'],
  ['strike','删除线','M18 7c0-5-12-5-12 0 0 3 3 4 6 5s6 2 6 5c0 5-12 5-12 0M3 12h18'],
  ['quote','引用','M10 6H4v7h6v-3c0 5-1 7-5 9M21 6h-6v7h6v-3c0 5-1 7-5 9'],
  ['code','行内代码','m8 7-5 5 5 5m8-10 5 5-5 5'],
  ['block','代码块','M3 4h18v16H3zM6 9l3 3-3 3m6 0h5'],
  ['bullet','无序列表','M3 6h1M3 12h1M3 18h1M8 6h13M8 12h13M8 18h13'],
  ['ordered','有序列表','M3 5l2-1v6M3 14c2-3 6 0 2 3l-2 2h4M10 7h11M10 16h11'],
  ['task','任务列表','m3 6 2 2 4-4M3 14h5v5H3zM12 7h9M12 16h9'],
  ['link','插入链接','M10 14l4-4M8 11l-3 3a4 4 0 0 0 5 6l3-3M16 13l3-3a4 4 0 0 0-5-6l-3 3'],
  ['image','插入图片地址','M3 4h18v16H3zM3 17l6-6 4 4 3-3 5 5M16 8h.1'],
  ['table','插入表格','M3 4h18v16H3zM3 9h18M3 14h18M9 9v11M15 9v11'],
] as const;
const extras = [['diagram','Mermaid 流程图'],['rule','分割线'],['clear','清除格式']] as const;
const shortcuts: Record<string,Format> = {b:'bold',i:'italic',k:'link'};

export function MarkdownToolbar({area,change}: {area:RefObject<HTMLTextAreaElement | null>; change:(text:string) => void}) {
  const root = useRef<HTMLDivElement>(null);
  const [menu,open] = useState<'heading' | 'table' | 'more' | null>(null);
  const [active,setActive] = useState(new Set<Format>());
  const [limit,show] = useState(tools.length as number);
  const [size,resize] = useState([2,3]);
  function sync() {
    const input = area.current;
    if (input) setActive(activeFormats(input.value,input.selectionStart));
  }
  function apply(action: Format) {
    const input = area.current;
    if (!input) return;
    open(null);
    const {from,to,insert,anchor,head} = formatMarkdown(input.value,input.selectionStart,input.selectionEnd,action);
    input.focus({preventScroll:true});
    input.setSelectionRange(from,to);
    if (!document.execCommand('insertText',false,insert)) {
      input.setRangeText(insert,from,to);
      change(input.value);
    }
    input.setSelectionRange(anchor,head);
    sync();
  }
  useLayoutEffect(() => {
    const observer = new ResizeObserver(([entry]) => show(Math.max(0,Math.floor((entry.contentRect.width-94)/32))));
    observer.observe(root.current!);
    return () => observer.disconnect();
  },[]);
  useEffect(() => {
    const input = area.current!;
    function key(event: KeyboardEvent) {
      if (event.isComposing || event.shiftKey || event.altKey || !(event.ctrlKey || event.metaKey)) return;
      const action = shortcuts[event.key.toLowerCase()];
      if (action) { event.preventDefault(); apply(action); }
    }
    sync();
    input.addEventListener('keydown',key);
    input.addEventListener('select',sync);
    input.addEventListener('input',sync);
    input.addEventListener('keyup',sync);
    input.addEventListener('click',sync);
    return () => {
      input.removeEventListener('keydown',key);
      input.removeEventListener('select',sync);
      input.removeEventListener('input',sync);
      input.removeEventListener('keyup',sync);
      input.removeEventListener('click',sync);
    };
  },[area,change]);
  useEffect(() => {
    if (!menu) return;
    function outside(event: Event) { if (!root.current?.contains(event.target as Node)) open(null); }
    function escape(event: KeyboardEvent) {
      if (event.key === 'Escape') { event.preventDefault(); open(null); area.current?.focus(); }
    }
    document.addEventListener('pointerdown',outside);
    document.addEventListener('keydown',escape);
    return () => { document.removeEventListener('pointerdown',outside); document.removeEventListener('keydown',escape); };
  },[area,menu]);
  const heading = [...active].find(action => action.startsWith('h'));
  function tool([action,label,path]: typeof tools[number], compact: boolean) {
    const shortcut = Object.keys(shortcuts).find(key => shortcuts[key] === action);
    const modifier = /Mac/.test(navigator.platform) ? '⌘' : 'Ctrl+';
    return <button key={action} aria-label={label} title={label + (shortcut ? `  ${modifier}${shortcut.toUpperCase()}` : '')}
      aria-pressed={action === 'table' ? menu === 'table' : active.has(action)}
      onClick={() => action === 'table' ? open(menu === 'table' ? null : 'table') : apply(action)}>
      <svg className="ico" viewBox="0 0 24 24" aria-hidden="true"><path d={path} /></svg>{!compact && label}</button>;
  }
  return <div className="md-tools" role="group" aria-label="Markdown 格式" ref={root} onMouseDown={event => event.preventDefault()}>
    <button aria-label="标题" title="标题" aria-expanded={menu === 'heading'} onClick={() => open(menu === 'heading' ? null : 'heading')}>
      {heading?.toUpperCase() ?? 'H'}<Icon name="i-chev-d" /></button>
    {tools.slice(0,limit).map(item => tool(item,true))}
    <button aria-label="更多格式" title="更多格式" aria-expanded={menu === 'more'} onClick={() => open(menu === 'more' ? null : 'more')}><Icon name="i-more" /></button>
    {menu && <div className={`md-popup ${menu}`}>
      {menu === 'heading' && Array.from({length:7},(_,level) => {
        const action: Format = level ? `h${level}` : 'paragraph';
        return <button key={action} aria-pressed={active.has(action)} onClick={() => apply(action)}>{level ? `H${level}　标题 ${level}` : '正文'}</button>;
      })}
      {menu === 'more' && <>{tools.slice(limit).map(item => tool(item,false))}
        {extras.map(([action,label]) => <button key={action} onClick={() => apply(action)}>{label}</button>)}</>}
      {menu === 'table' && <><span>{size[0]} 行 × {size[1]} 列 · 含表头</span>
        {Array.from({length:48},(_,index) => {
          const row = Math.floor(index/8)+1;
          const column = index%8+1;
          return <button key={index} aria-label={`${row} 行 ${column} 列`} aria-pressed={row<=size[0] && column<=size[1]}
            onMouseEnter={() => resize([row,column])} onFocus={() => resize([row,column])} onClick={() => apply(`table:${row}:${column}`)} />;
        })}</>}
    </div>}
  </div>;
}
