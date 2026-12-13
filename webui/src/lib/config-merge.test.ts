import test from 'node:test';
import assert from 'node:assert/strict';
import { mergeLlmConfig } from './config-merge';
import { apiTypes, canTestProvider, newProviderConfig, resolveApiType } from './provider';

test('preserves direct connections and distinguishes inherited proxy settings', () => {
  const providers = mergeLlmConfig({}, { direct: { proxy: '' }, inherited: { proxy: null } }, []).providers;
  assert.deepEqual(providers, { direct: { proxy: '' }, inherited: {} });
});

test('presets populate config without leaking metadata or treating prefixes as models', () => {
  const preset = { name: 'gemini', apiType: 'openai', apiBase: 'https://example.test', modelPrefixes: ['gemini-'] } as const;
  const config = newProviderConfig(preset);
  assert.deepEqual(mergeLlmConfig({}, { gemini: config }, []).providers, {
    gemini: { apiType: 'openai', apiBase: preset.apiBase, apiKey: '' },
  });
  assert.equal(resolveApiType(undefined, { ...preset, apiType: 'anthropic' }), 'anthropic');
  assert.equal(newProviderConfig(preset, 'openai_responses').apiType, 'openai_responses');
});

test('new providers default to the first protocol and preserve every explicit protocol', () => {
  assert.equal(newProviderConfig().apiType, apiTypes[0]);
  for (const apiType of apiTypes) {
    const config = newProviderConfig(undefined, apiType);
    assert.deepEqual(mergeLlmConfig({}, { custom: config }, []).providers, { custom: { ...config, apiType } });
  }
});

test('only Ollama can test without a key or explicit base and unknown protocols cannot be saved', () => {
  for (const protocol of apiTypes) {
    assert.equal(canTestProvider(protocol, ' '), protocol === 'ollama');
    assert.ok(canTestProvider(protocol, 'key'));
  }
  for (const apiType of ['gemini', 'unknown', '', null]) {
    assert.equal(canTestProvider(apiType, 'key'), false);
    assert.throws(() => mergeLlmConfig({}, { custom: { apiType } }, []), /apiType/);
  }
});

test('only HTTP(S) loopback OpenAI endpoints can omit credentials in addition to Ollama', () => {
  for (const protocol of ['openai', 'openai_responses']) {
    for (const base of ['http://localhost:8000/v1', 'https://127.12.0.1', 'http://[::1]:8080']) {
      assert.ok(canTestProvider(protocol, '', base));
      assert.equal(canTestProvider('anthropic', '', base), false);
    }
    for (const base of ['https://localhost.example', 'http://127.0.0.1.example', 'ftp://localhost', 'bad', 'http://192.168.1.1']) {
      for (const key of ['', 'dummy', 'ollama']) assert.equal(canTestProvider(protocol, key, base), false);
    }
  }
});

test('merges LLM edits into the latest config without overwriting concurrent changes', () => {
  const latest = {
    gateway: { port: 19999 },
    providers: { old: { apiKey: 'old' } },
    agents: { defaults: { maxIterations: 42, model: 'old' }, list: [{ id: 'ops' }] },
  };
  const merged = mergeLlmConfig(latest, { openai: { apiKey: 'new' } }, [
    { model: 'gpt-test', provider: 'openai', weight: 1, priority: 1 },
  ]);

  assert.deepEqual(merged.gateway, { port: 19999 });
  assert.deepEqual(merged.agents.list, [{ id: 'ops' }]);
  assert.equal(merged.agents.defaults.maxIterations, 42);
  assert.equal(merged.agents.defaults.model, 'gpt-test');
  assert.deepEqual(merged.providers, { openai: { apiKey: 'new' } });
});
