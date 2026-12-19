import type { MemoryGroup } from './fixtures';

export function memoryText(content: string) {
  return content.replace(/\r\n/g, '\n').replace(/^- /gm, '');
}

export function memoryDraft(text: string, original: string) {
  const lines = new Map<string, string[]>();
  for (const line of original.replace(/\r\n/g, '\n').split('\n').reverse()) {
    const key = memoryText(line);
    if (!lines.has(key)) lines.set(key, []);
    lines.get(key)!.push(line);
  }
  return text.split('\n').map(line => lines.get(line)?.pop() ??
    (line.trim() && !line.startsWith('- ') ? `- ${line}` : line)).join('\n');
}

type Row = MemoryGroup['rows'][number];
type Suggestion = { row: Row; other?: Row; reason: '疑似重复' | '可能矛盾' | '可能过期' };

function signature(text: string) {
  const lower = text.toLowerCase();
  const positive = lower.replace(/不再|不要|禁止|不|从未|没有|\b(?:not|never|no)\b/gu, '');
  const normalized = positive.replace(/[\s\p{P}]/gu, '');
  const chars = Array.from(normalized);
  const pairs = new Set(chars.slice(1).map((char, index) => chars[index] + char));
  return { pairs, negative: positive !== lower, normalized };
}

export function memorySuggestions(rows: Row[], today = new Date().toLocaleDateString('sv-SE')) {
  const suggestions: Suggestion[] = [];
  const byPair = new Map<string, { row: Row; key: ReturnType<typeof signature> }[]>();
  for (const row of rows) {
    if (!row.canonical || !row.content) continue;
    const deadline = row.content.match(/(?:截止|截至|到期|有效期至|expires?\s*(?:on)?)\s*[:：]?\s*(\d{4}-\d{2}-\d{2})/i)?.[1];
    if (deadline && deadline < today && !Number.isNaN(Date.parse(deadline)) && new Date(deadline).toISOString().startsWith(deadline)) {
      suggestions.push({ row, reason: '可能过期' });
    }
    const key = signature(row.content);
    if (key.normalized.length < 4) continue;
    const current = { row, key };
    const overlap = new Map<typeof current, number>();
    for (const pair of key.pairs) {
      const bucket = `${row.canonical.file}:${pair}`;
      const previous = byPair.get(bucket) ?? [];
      for (const candidate of previous) overlap.set(candidate, (overlap.get(candidate) ?? 0) + 1);
      previous.push(current);
      if (previous.length > 64) previous.shift();
      byPair.set(bucket, previous);
    }
    let best = 0.8;
    let match: Suggestion | undefined;
    for (const [candidate, count] of overlap) {
      const score = 2 * count / (key.pairs.size + candidate.key.pairs.size);
      if (score < best) continue;
      best = score;
      const conflict = key.negative !== candidate.key.negative || key.normalized.match(/\d+/g)?.join() !== candidate.key.normalized.match(/\d+/g)?.join();
      match = { row, other: candidate.row, reason: conflict ? '可能矛盾' : '疑似重复' };
    }
    if (match) suggestions.push(match);
  }
  return suggestions;
}
