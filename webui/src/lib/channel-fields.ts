import type { ChannelFieldSpec } from './api';

export function accountChanges(
  specs: readonly Pick<ChannelFieldSpec, 'key' | 'kind'>[],
  values: Record<string, string>,
  initial: Record<string, string | boolean>,
  invalidNumber: (key: string) => string = (key) => key,
) {
  const changes: Record<string, string | string[] | number | null> = {};
  for (const { key, kind } of specs) {
    const raw = values[key] ?? '';
    if (raw === (initial[key] ?? '')) continue;
    if (kind === 'list') {
      changes[key] = raw.split(',').map((item) => item.trim()).filter(Boolean);
    } else if (kind === 'number') {
      const number = Number(raw);
      if (!Number.isSafeInteger(number)) throw new Error(invalidNumber(key));
      changes[key] = raw.trim() ? number : null;
    } else {
      changes[key] = kind === 'optional' && !raw.trim() ? null : raw;
    }
  }
  return changes;
}
