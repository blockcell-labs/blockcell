export function symbols(text: string) {
  const entries: { name: string; line: number }[] = [];
  const declaration = /^\s*(?:(?:export|default|async|pub|public|private|static|abstract)\s+)*(?:(?:class|function\*?|fn|def|struct|enum|trait|interface|type|func)\s+([\p{L}_$][\p{L}\p{N}_$]*)|(?:const|let|var)\s+([\w$]+)\s*=\s*(?:async\s+)?(?:function\b|[^;]*=>)|#{1,6}\s+(.+))/u;
  for (const [index, line] of text.split('\n').entries()) {
    const match = declaration.exec(line.slice(0, 512));
    if (match) entries.push({ name: (match[1] || match[2] || match[3]).trim(), line: index + 1 });
    if (entries.length >= 300) break;
  }
  return entries;
}

export function conflictBlocks(text: string) {
  const blocks: { from: number; to: number; ours: string; theirs: string }[] = [];
  const marks = /^(<{7}|\|{7}|={7}|>{7})(?: [^\r\n]*)?\r?(?:\n|$)/gm;
  let start = -1, ours = -1, base = -1, separator = -1, theirs = -1;
  for (const mark of text.matchAll(marks)) {
    const index = mark.index;
    const next = index + mark[0].length;
    if (mark[1][0] === '<' && start < 0) { start = index; ours = next; }
    else if (mark[1][0] === '|' && start >= 0 && separator < 0 && base < 0) base = index;
    else if (mark[1][0] === '=' && start >= 0 && separator < 0) { separator = index; theirs = next; }
    else if (mark[1][0] === '>' && separator >= 0) {
      blocks.push({ from: start, to: next, ours: text.slice(ours, base < 0 ? separator : base), theirs: text.slice(theirs, index) });
      start = ours = base = separator = theirs = -1;
    } else if (start >= 0) return [];
  }
  return start < 0 ? blocks : [];
}
