import test from 'node:test';
import assert from 'node:assert/strict';
import { accountChanges } from './channel-fields';

test('dynamic account fields preserve untouched masks and inherited defaults', () => {
  const specs = [
    { key: 'credential', kind: 'text' }, { key: 'port', kind: 'number' },
    { key: 'rooms', kind: 'list' }, { key: 'proxy', kind: 'optional' },
  ] as const;
  const initial = { credential: '******', port: '', proxy: 'url' };
  assert.deepEqual(accountChanges(specs, { ...initial, rooms: 'a, b,', proxy: '' }, initial),
    { rooms: ['a', 'b'], proxy: null });
  assert.deepEqual(accountChanges(specs, { port: '42' }, {}), { port: 42 });
});
