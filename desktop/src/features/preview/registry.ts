const formats = [
  ['archive', 'archive', /\.(zip|jar|apk|tar|tgz|gz|7z|rar|tar\.xz|tar\.bz2|tbz2|txz)$/i],
  ['sheet', 'sheet', /\.(xlsx|xlsm|xls|ods)$/i],
  ['csv', 'sheet', /\.(csv|tsv)$/i],
  ['document', 'doc', /\.(docx|pptx|epub|odt|odp)$/i],
  ['pdf', 'doc', /\.pdf$/i],
  ['markdown', 'doc', /\.(md|markdown|mdx)$/i],
  ['image', 'image', /\.(png|jpe?g|gif|bmp|webp|svg|ico|avif|tiff?)$/i],
  ['audio', 'media', /\.(mp3|wav|flac|ogg|m4a|aac|opus)$/i],
  ['video', 'media', /\.(mp4|mov|webm|m4v|ogv|mkv)$/i],
  ['html', 'code', /\.html?$/i],
  ['json', 'code', /\.(json|geojson|ipynb)$/i],
  ['code', 'code', /(?:^|\/)(?:Dockerfile|Makefile|.*\.(?:[cm]?[jt]sx?|css|scss|less|vue|svelte|py|rb|rs|go|java|kt|swift|cpp|hpp|h|c|cs|php|lua|sh|zsh|bash|ps1|sql|xml|ya?ml|toml|rhai|jsonl|ndjson|ini|conf|env|gitignore))$/i],
  ['text', 'doc', /(?:^|\/)(?:README|LICENSE|.*\.(?:txt|log|rst|srt|vtt|tex|diff|patch))$/i],
] as const;

export function renderer(path: string) {
  return formats.find(([, , pattern]) => pattern.test(path))?.[0] ?? 'file';
}

export function category(path: string) {
  return formats.find(([, , pattern]) => pattern.test(path))?.[1] ?? 'other';
}

export function detect(path: string, bytes: Uint8Array): ReturnType<typeof renderer> {
  const known = renderer(path);
  if (known !== 'file') return known;
  const head = String.fromCharCode(...bytes.subarray(0, 12));
  if (head.startsWith('%PDF-')) return 'pdf';
  if (/^(PK\x03\x04|\x1f\x8b)/.test(head)) return 'archive';
  if (/^(\x89PNG|GIF8|\xff\xd8\xff|RIFF....WEBP)/.test(head)) return 'image';
  if (/^(\xff\xfe|\xfe\xff)/.test(head)) return 'text';
  return bytes.some(value => value < 9 || (value > 13 && value < 32)) ? 'file' : 'text';
}

export function decode(bytes: Uint8Array, encoding = '') {
  if (encoding) return new TextDecoder(encoding).decode(bytes);
  if (bytes[0] === 255 && bytes[1] === 254) return decode(bytes, 'utf-16le');
  if (bytes[0] === 254 && bytes[1] === 255) return decode(bytes, 'utf-16be');
  try { return new TextDecoder('utf-8', { fatal: true }).decode(bytes); }
  catch { return decode(bytes, 'gb18030'); }
}

export function parseDelimited(text: string, delimiter: string) {
  const rows: string[][] = [];
  let row: string[] = [], cell = '', quoted = false;
  for (let index = 0; index < text.length; index++) {
    const char = text[index];
    if (char === '"' && (quoted || !cell)) {
      if (quoted && text[index + 1] === '"') { cell += '"'; index++; }
      else quoted = !quoted;
    } else if (!quoted && (char === delimiter || char === '\n' || char === '\r')) {
      if (row.length < 128) row.push(cell);
      cell = '';
      if (char !== delimiter) {
        rows.push(row); row = [];
        if (char === '\r' && text[index + 1] === '\n') index++;
        if (rows.length >= 10000) return rows;
      }
    } else cell += char;
  }
  if (cell || row.length || text.endsWith('"')) rows.push([...row, cell].slice(0, 128));
  return rows;
}
