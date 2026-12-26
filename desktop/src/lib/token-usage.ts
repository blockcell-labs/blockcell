interface Counts { calls: number; reported: number; total: number | null }
export interface Bucket extends Counts {
  period: string; model: string; input: number | null; output: number | null;
  cache_read: number | null; cache_write: number | null;
}
export interface UsageReport {
  buckets: Bucket[];
  rows: (Counts & { session: string | null; source: string; turn: string; provider: string; model: string; at: number })[];
  more: boolean;
}

export function usageSummary(rows: Bucket[]) {
  const periods = new Map<string, Counts>();
  const models = new Map<string, Counts>();
  const totals: Counts = { calls: 0, reported: 0, total: null };
  function add(target: Counts, row: Counts) {
    target.calls += row.calls;
    target.reported += row.reported;
    if (row.total !== null) target.total = (target.total ?? 0) + row.total;
  }
  for (const row of rows) {
    add(totals, row);
    function group(map: Map<string, Counts>, key: string) {
      const item = map.get(key) ?? { calls: 0, reported: 0, total: null };
      add(item, row);
      map.set(key, item);
    }
    group(periods, row.period);
    group(models, row.model);
  }
  const parts = (['input', 'output', 'cache_read', 'cache_write'] as const).map(key =>
    rows.reduce<number | null>((sum, row) => row[key] == null ? sum : (sum ?? 0) + row[key], null));
  return { ...totals, parts, periods, models: [...models].map(([name, counts]) => ({ name, ...counts }))
    .sort((left, right) => (right.total ?? -1) - (left.total ?? -1)) };
}

export function usagePeriods(days: number, rows: Bucket[], now = new Date()) {
  if (days === 1) return Array.from({ length: 8 }, (_, index) => String(index));
  if (!days) return [...new Set(rows.map(row => row.period))].sort();
  return Array.from({ length: days }, (_, index) => {
    const date = new Date(now.getFullYear(), now.getMonth(), now.getDate() - days + index + 1);
    return [date.getFullYear(), date.getMonth() + 1, date.getDate()].map(part => String(part).padStart(2, '0')).join('-');
  });
}
