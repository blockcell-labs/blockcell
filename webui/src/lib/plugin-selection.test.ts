import test from 'node:test';
import assert from 'node:assert/strict';
import { editPluginList, pluginUpdate, setOnlyMode } from './plugin-selection';

test('only omitted and only empty are distinct in both directions', () => {
  const defaults = { exclude: ['remote'] };
  const empty = setOnlyMode(defaults, true);
  assert.deepEqual(empty, { only: [], exclude: ['remote'] });
  assert.deepEqual(setOnlyMode(empty, false), defaults);
  assert.deepEqual(pluginUpdate(defaults, empty), { previous: defaults, selection: empty });
});

test('removing the last inclusion never enables all plugins', () => {
  const saved = { only: ['local'], exclude: ['unknown'] };
  assert.deepEqual(editPluginList(saved, 'only', 'local', false), { only: [], exclude: ['unknown'] });
  assert.deepEqual(saved.only, ['local']);
});

test('root edits preserve unrelated IDs and do not serialize agent overrides or catalog metadata', () => {
  const saved = { exclude: ['unknown'], agents: { ops: { only: [] } }, restartRequired: true };
  const draft = editPluginList(saved, 'exclude', 'local', true);
  assert.deepEqual(pluginUpdate(saved, draft), {
    previous: { exclude: ['unknown'] }, selection: { exclude: ['unknown', 'local'] },
  });
  assert.deepEqual(editPluginList(draft, 'exclude', 'local', true), draft);
});
