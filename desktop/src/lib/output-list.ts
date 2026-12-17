import { category } from '../features/preview/registry.ts';
import type { Artifact } from './artifacts';

export const filters = { all: '全部', doc: '文档', code: '代码', image: '图片', sheet: '表格', other: '其他' };
type Filter = keyof typeof filters;
type Sort = 'recent' | 'name';
export type ListOptions = { query: string; filter: Filter; sort: Sort; collapsed: string[]; top: number };
const natural = new Intl.Collator('zh-CN', { numeric: true, sensitivity: 'base' });

export function outputList(recent: Artifact[], query: string, filter: Filter, sort: Sort) {
  const counts = {all: recent.length, doc: 0, code: 0, image: 0, sheet: 0, other: 0};
  const names = new Set<string>();
  const duplicates = new Set<string>();
  const entries = recent.map(file => {
    const categoryName = category(file.path);
    const kind = categoryName === 'media' || categoryName === 'archive' ? 'other' : categoryName;
    counts[kind]++;
    if (names.has(file.name)) duplicates.add(file.name);
    names.add(file.name);
    return {file, kind};
  });
  const selected = counts[filter] ? filter : 'all';
  const needle = query.trim().toLowerCase();
  const current: Artifact[] = [];
  const previous: Artifact[] = [];
  for (const {file, kind} of entries) {
    if (selected !== 'all' && selected !== kind || !file.path.toLowerCase().includes(needle)) continue;
    (file.turn === recent[0].turn ? current : previous).push(file);
  }
  const groups = [{key:'current', label:'本轮产出', files:current}, {key:'previous', label:'之前产出', files:previous}];
  if (sort === 'name') for (const group of groups) {
    group.files.sort((left, right) => natural.compare(left.name, right.name) || natural.compare(left.path, right.path));
  }
  return {counts, selected, duplicates, groups:groups.filter(group => group.files.length)};
}
