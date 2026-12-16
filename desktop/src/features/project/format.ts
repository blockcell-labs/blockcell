export function formatJson(text: string) {
  JSON.parse(text);
  const newline = text.includes('\r\n') ? '\r\n' : '\n';
  let depth = 0, previous = '', result = '';
  for (const [token] of text.matchAll(/"(?:[^"\\]|\\.)*"|[{}\[\],:]|[^\s{}\[\],:"]+/g)) {
    const closing = token === ']' || token === '}';
    const opened = previous === '[' || previous === '{';
    if (closing) depth--;
    if (previous === ':') result += ' ';
    else if (previous === ',' || closing !== opened) result += newline + '  '.repeat(depth);
    result += token;
    if (token === '[' || token === '{') depth++;
    if (depth > 128 || result.length > 1024 * 1024) throw Error('格式化结果过大或嵌套过深');
    previous = token;
  }
  return result + (text.endsWith('\n') ? newline : '');
}
