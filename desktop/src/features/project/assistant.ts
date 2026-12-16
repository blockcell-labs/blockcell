export interface Location { path: string; line: number; message: string }
export interface IndexedFile { path: string; symbols: { name: string; line: number }[] }
export interface Suggestion {
  tag: string; original: string; from: number; to: number; selected: string;
  phase: 'draft' | 'waiting' | 'streaming' | 'done' | 'invalid'; result?: string; skipped?: number[];
}

export function proposalText(text: string, tag: string, streaming: boolean) {
  const value = text.trim().replace(/\r\n/g, '\n');
  const prefix = '```' + tag + '\n';
  if (!value.startsWith(prefix) || value.length > 32768 || value.includes('\0')) return;
  const body = value.slice(prefix.length);
  const closed = body.endsWith('\n```');
  if (!closed && !streaming) return;
  const result = closed ? body.slice(0, -4) : body;
  if (!/^```/m.test(result)) return result;
}

export function sections(before: string, after: string) {
  const left = before.match(/[^\n]*\n|[^\n]+$/g) ?? [];
  const right = after.match(/[^\n]*\n|[^\n]+$/g) ?? [];
  const width = right.length + 1;
  if ((left.length + 1) * width > 400000) {
    let start = 0, end = 0;
    const limit = Math.min(left.length, right.length);
    while (start < limit && left[start] === right[start]) start++;
    while (start + end < limit && left[left.length - end - 1] === right[right.length - end - 1]) end++;
    const prefix = left.slice(0, start).join('');
    const suffix = left.slice(left.length - end).join('');
    return [{ before: prefix, after: prefix },
      { before: left.slice(start, left.length - end).join(''), after: right.slice(start, right.length - end).join('') },
      { before: suffix, after: suffix }].filter(part => part.before || part.after);
  }
  const lengths = new Uint16Array((left.length + 1) * width);
  for (let row = left.length - 1; row >= 0; row--) {
    for (let col = right.length - 1; col >= 0; col--) {
      const pos = row * width + col;
      lengths[pos] = left[row] === right[col] ? 1 + lengths[pos + width + 1] : Math.max(lengths[pos + width], lengths[pos + 1]);
    }
  }
  const parts: { before: string; after: string }[] = [];
  let row = 0, col = 0, same: boolean | undefined;
  while (row < left.length || col < right.length) {
    const equal = left[row] === right[col];
    if (same !== equal) parts.push({ before: '', after: '' });
    same = equal;
    const part = parts[parts.length - 1];
    const pos = row * width + col;
    if (equal) { part.before += left[row++]; part.after += right[col++]; }
    else if (col === right.length || (row < left.length && lengths[pos + width] >= lengths[pos + 1])) part.before += left[row++];
    else part.after += right[col++];
  }
  return parts.length > 120 ? [{ before, after }] : parts;
}

export function terminalErrors(output: string) {
  const locations: Location[] = [];
  const lines = output.slice(-32768).replace(/\x1b\][^\x07\x1b]*(?:\x07|\x1b\\|$)|\x1b\[[0-?]*[ -/]*[@-~]/g, '')
    .split(/[\r\n]+/).map(line => line.replace(/[\x00-\x1f\x7f]/g, '').trim().slice(0, 360))
    .filter(line => /\b(?:\w*error\b|failed|failure|panic|fatal|exception|traceback)|错误|失败|:\d+:\d+|\(\d+,\d+\)/i.test(line))
    .slice(-12).map(line => line.replace(/(?:authorization|bearer|password|passwd|secret|token|api[_-]?key|cookie|private[_-]?key)\b.*/i, '[已隐藏]')
      .replace(/(?:\b(?:sk-|gh[pousr]_|AKIA)[\w-]+|[\w+/-]{32,}={0,2}|https?:\/\/\S+)/g, '[已隐藏]')
      .replace(/(^|\s|\()\/(?:[^\s:]+)/g, '$1[本机路径]'));
  for (const message of lines) {
    const hit = message.match(/(?:^|\s|\()(?:\.\/)?([\w@-][\w@./-]*\.\w+)(?::(\d+)(?::\d+)?|\((\d+),\d+\))/);
    if (!hit || hit[1].split('/').some(part => !part || part.startsWith('.'))) continue;
    const line = Number(hit[2] || hit[3]);
    if (Number.isSafeInteger(line) && line > 0) locations.push({ path: hit[1], line, message });
  }
  return { locations, summary: lines.join('\n').slice(-2400) };
}

export function recommend(items: IndexedFile[], active: string, source: string, recent: string[]) {
  const names = new Set(source.slice(0, 65536).match(/[\w$]+/g));
  const folder = active.slice(0, active.lastIndexOf('/') + 1);
  return items.filter(item => item.path !== active).map(item => {
    const sibling = item.path.slice(0, item.path.lastIndexOf('/') + 1) === folder;
    const symbol = item.symbols.find(entry => names.has(entry.name));
    const score = (symbol ? 8 : 0) + (sibling ? 2 : 0) + Number(recent.includes(item.path));
    return { path: item.path, score, reason: symbol?.name || (sibling ? '同目录' : '最近打开') };
  }).filter(item => item.score).sort((left, right) => right.score - left.score).slice(0, 6);
}
