const marks = {bold:'**', italic:'*', strike:'~~', code:'`'};
const prefixes = {quote:'> ', bullet:'- ', ordered:'1. ', task:'- [ ] '};
const prefix = /^(#{1,6}|>|[-+*] \[[ xX]\]|[-+*]|\d+[.)])[ \t]+/;
const inline = /(`[^`\n]+`|\*\*[^*\n]+\*\*|~~[^~\n]+~~|\*[^*\n]+\*)/g;
export type Format = keyof typeof marks | keyof typeof prefixes | `h${number}` | `table:${number}:${number}` |
  'paragraph' | 'link' | 'image' | 'block' | 'diagram' | 'rule' | 'clear';

function lineFormat(line: string): Format {
  const marker = prefix.exec(line)?.[1];
  if (!marker) return 'paragraph';
  if (marker.startsWith('#')) return `h${marker.length}`;
  if (marker === '>') return 'quote';
  if (/^\d/.test(marker)) return 'ordered';
  return marker.includes('[') ? 'task' : 'bullet';
}

function spanAt(text: string, position: number) {
  const start = position ? text.lastIndexOf('\n',position - 1) + 1 : 0;
  const end = text.indexOf('\n',position);
  for (const match of text.slice(start,end < 0 ? undefined : end).matchAll(inline)) {
    const from = start + match.index;
    const to = from + match[0].length;
    if (position <= from || position >= to) continue;
    const action: keyof typeof marks = match[0].startsWith('**') ? 'bold' : match[0][0] === '*' ? 'italic' : match[0][0] === '`' ? 'code' : 'strike';
    return {from,to,action,marker:marks[action]};
  }
}

export function activeFormats(text: string, position: number) {
  const active = new Set<Format>([lineFormat(text.slice(position ? text.lastIndexOf('\n',position - 1) + 1 : 0))]);
  const span = spanAt(text,position);
  if (span) active.add(span.action);
  return active;
}

export function formatMarkdown(text: string, start: number, end: number, action: Format) {
  const selected = text.slice(start,end);
  function edit(insert: string, offset: number, size: number, from = start, to = end) {
    return {from,to,insert,anchor:from + offset,head:from + offset + size};
  }
  const span = spanAt(text,start);
  if (span && (action === span.action || action === 'clear') && end <= span.to - span.marker.length) {
    const inner = span.from + span.marker.length;
    return edit(text.slice(inner,span.to - span.marker.length),Math.max(0,start-inner),end-start,span.from,span.to);
  }
  if (action in marks) {
    const marker = marks[action as keyof typeof marks];
    const body = selected || (action === 'code' ? '代码' : '文字');
    return edit(marker + body + marker,marker.length,body.length);
  }
  if (action === 'image' || action === 'link') {
    const label = selected || (action === 'image' ? '图片说明' : '链接文字');
    const before = `${action === 'image' ? '!' : ''}[${label}](`;
    return edit(`${before}https://)`,before.length,8);
  }
  if (action === 'block' || action === 'diagram' || action === 'rule' || action.startsWith('table:')) {
    const from = action === 'rule' || action.startsWith('table:') ? end : start;
    const left = text.slice(0,from);
    const right = text.slice(end);
    const before = !left || left.endsWith('\n\n') ? '' : left.endsWith('\n') ? '\n' : '\n\n';
    const after = !right || right.startsWith('\n\n') ? '' : right.startsWith('\n') ? '\n' : '\n\n';
    let block = '---';
    let focus = '';
    if (action.startsWith('table:')) {
      const [,rows,columns] = action.split(':').map(Number);
      const row = (cell: (index:number) => string) => `| ${Array.from({length:columns},(_,index) => cell(index)).join(' | ')} |`;
      block = [row(index => `列${index+1}`),row(() => '---'),...Array(rows-1).fill(row(() => ''))].join('\n');
      focus = '列1';
    } else if (action !== 'rule') {
      let width = 3;
      for (const match of selected.matchAll(/`+/g)) width = Math.max(width,match[0].length+1);
      const fence = '`'.repeat(width);
      focus = selected || (action === 'diagram' ? 'flowchart TD\n    A[开始] --> B[结束]' : '代码');
      block = `${fence}${action === 'diagram' ? 'mermaid' : ''}\n${focus}\n${fence}`;
    }
    const offset = action.startsWith('table:') ? 2 : action === 'rule' ? block.length : block.indexOf('\n')+1;
    return edit(before+block+after,before.length+offset,focus.length,from,end);
  }
  const from = start ? text.lastIndexOf('\n',start-1)+1 : 0;
  const next = text.indexOf('\n',end > start && text[end-1] === '\n' ? end-1 : end);
  const to = next < 0 ? text.length : next;
  if (action === 'clear') {
    const body = (selected || text.slice(from,to)).split('\n').map((line,index) => {
      const content = selected && start !== from && !index ? line : line.replace(prefix,'');
      return content.replace(inline, token => token.replace(/^(\*\*|~~|`|\*)(.*)\1$/, '$2')).replace(/!?\[([^\]]+)\]\([^)]+\)/g,'$1');
    }).join('\n');
    return selected ? edit(body,0,body.length) : edit(body,Math.min(start-from,body.length),0,from,to);
  }
  const lines = text.slice(from,to).split('\n');
  const remove = lines.every(line => !line || lineFormat(line) === action);
  let number = 0;
  const insert = lines.map(line => {
    if (!line && lines.length > 1) return '';
    const body = line.replace(prefix,'');
    if (remove || action === 'paragraph') return body;
    if (action.startsWith('h')) return '#'.repeat(Number(action[1]))+' '+body;
    if (action === 'ordered') return `${++number}. ${body}`;
    return prefixes[action as keyof typeof prefixes] + body;
  }).join('\n');
  if (start === end) return edit(insert,Math.max(0,insert.length-(to-start)),0,from,to);
  return edit(insert,0,insert.length,from,to);
}
