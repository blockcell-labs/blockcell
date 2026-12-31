import { useEffect, useId, useRef, useState } from 'react';
import { Dropdown } from '../components/Dropdown';
import { Icon } from '../components/icons';
import { Modal } from '../components/ui';
import { API, ApiError, type ConfigDocument, type ProviderPreset } from '../lib/api';
import { configString, effectiveModel, modelSaveError, protocols } from '../lib/config';
import { buildModelSetup, connectionError, newModelSetup, normalizeEndpoint, setupConnection, updateSetup } from '../lib/model-setup';
import { store, useApp } from '../lib/store';
import { isTauri } from '../lib/tauri';
import './model-setup.css';

const localPresets = [
  { name: 'ollama', label: 'Ollama', apiType: 'ollama', apiBase: 'http://localhost:11434' },
  { name: 'lm-studio', label: 'LM Studio', apiType: 'openai', apiBase: 'http://localhost:1234/v1' },
  { name: 'vllm', label: 'vLLM', apiType: 'openai', apiBase: 'http://localhost:8000/v1' },
];
const modes = [
  { id: 'custom', label: 'OpenAI 兼容', icon: 'i-cell' },
  { id: 'official', label: '官方供应商', icon: 'i-globe' },
  { id: 'local', label: '本地模型', icon: 'i-cpu' },
] as const;
type Mode = typeof modes[number]['id'];
type Phase = 'edit' | 'testing' | 'saving' | 'saved' | 'restarting' | 'waiting';
const conflict = '配置或连接已变化，请关闭向导并重新打开。';

export function useProviderPresets() {
  const [presets, setPresets] = useState<ProviderPreset[]>([]);
  const [presetError, setPresetError] = useState(false);
  useEffect(() => {
    let active = true;
    API.providerPresets().then(items => {
      if (!Array.isArray(items)) throw new Error();
      if (active) setPresets(items.filter(item => Object.hasOwn(protocols, item.apiType)));
    }).catch(() => { if (active) setPresetError(true); });
    return () => { active = false; };
  }, []);
  return { presets, presetError };
}

export function ModelSetup({ doc, saved, close, apply }: {
  doc: ConfigDocument; saved: ConfigDocument; close: () => void;
  apply?: (next: ConfigDocument, provider: string) => void;
}) {
  const app = useApp();
  const first = !apply;
  const native = isTauri();
  const id = useId();
  const [base] = useState({ doc, saved });
  const [mode, setMode] = useState<Mode>('custom');
  const [preset, setPreset] = useState('');
  const { presets, presetError } = useProviderPresets();
  const official = presets.filter(item => !localPresets.some(local => local.name === item.name));
  const [form, setForm] = useState(() => newModelSetup(doc));
  const [visible, setVisible] = useState(false);
  const [notice, setNotice] = useState('');
  const [error, setError] = useState('');
  const [models, setModels] = useState<string[]>([]);
  const [listing, setListing] = useState(false);
  const [verified, setVerified] = useState(false);
  const [phase, setPhase] = useState<Phase>(first && app.modelSetupRevision === saved._revision ? 'saved' : 'edit');
  const request = useRef<AbortController | null>(null);
  const finished = phase === 'saved' || phase === 'restarting' || phase === 'waiting';
  const busy = phase !== 'edit' && phase !== 'saved';
  const connected = app.conn === 'ready';
  const pooled = effectiveModel(base.doc).index >= 0;
  const protocol = protocols[form.apiType as keyof typeof protocols];

  useEffect(() => () => request.current?.abort(), []);

  useEffect(() => {
    if (!finished) return;
    if (connected && app.health?.needs_model_setup === false) {
      close();
      store.newSession();
      store.toast('模型已就绪，可以开始对话');
    }
  }, [finished, connected, app.health, close]);

  useEffect(() => {
    if (phase !== 'waiting') return;
    const timer = window.setTimeout(() => {
      setPhase('saved');
      setError('尚未确认模型已就绪，请检查本地网关后重试。');
    }, 25000);
    return () => window.clearTimeout(timer);
  }, [phase]);

  function cancelListing() {
    request.current?.abort();
    setListing(false);
    setNotice('');
  }

  function select(next: Mode, selected?: ProviderPreset) {
    cancelListing();
    setModels([]);
    setVisible(false);
    setMode(next);
    setPreset(selected?.name ?? '');
    setForm(newModelSetup(base.doc, selected));
    setVerified(false);
    setError('');
  }

  function switchMode(next: Mode) {
    if (mode === next) return;
    if (next === 'official') select(next, official.find(item => item.name === 'openai') ?? official[0]);
    else select(next, next === 'local' ? localPresets[0] : undefined);
  }

  function change(patch: Partial<typeof form>) {
    const next = updateSetup(form, patch);
    if (next.apiBase !== form.apiBase || next.apiType !== form.apiType || next.apiKey !== form.apiKey || next.proxy !== form.proxy) {
      cancelListing();
      setModels([]);
      if (!('apiKey' in patch)) {
        setVisible(false);
        if (form.apiKey) setNotice('连接信息已更改，请重新输入密钥。');
      }
    }
    setForm(next);
    setVerified(false);
    setError('');
  }

  function normalize() {
    if (!form.apiBase) return;
    try {
      const endpoint = normalizeEndpoint(form.apiBase, form.apiType);
      if (endpoint.apiBase !== form.apiBase || endpoint.apiType !== form.apiType) {
        setForm({ ...form, ...endpoint });
        setNotice(`已识别 ${protocols[endpoint.apiType as keyof typeof protocols]}，将使用上方 API 根地址。`);
      }
    } catch (reason) { setError((reason as Error).message); }
  }

  async function fetchModels() {
    if (!current()) { setError(conflict); return; }
    let body;
    try { body = setupConnection(base.doc, base.saved, form); }
    catch (reason) { setError((reason as Error).message); return; }
    cancelListing();
    setModels([]);
    setVisible(false);
    const controller = new AbortController();
    request.current = controller;
    setListing(true);
    setError('');
    try {
      const response = await API.providerModels(body, controller.signal);
      if (controller.signal.aborted) return;
      const ids = [...new Set((response.models ?? []).filter(item => typeof item === 'string' && item.trim()))];
      if (!ids.length) {
        setNotice('未获取到模型列表，请检查地址和密钥，或直接手填模型 ID。');
      } else {
        setModels(ids);
        if (ids.length === 1) setForm(current => current.model ? current : { ...current, model: ids[0] });
      }
    } catch {
      if (!controller.signal.aborted) setNotice('获取列表失败，仍可手填模型 ID 并测试连接。');
    } finally {
      if (!controller.signal.aborted) setListing(false);
    }
  }

  async function activate() {
    if (!native) return;
    setError('');
    setPhase('restarting');
    if (store.getSnapshot().conn !== 'ready') {
      await store.retryGateway();
    } else if (!await store.restartGateway(true)) {
      setPhase('saved');
      setError('网关尚未重启。可稍后重试，无需再次测试或保存。');
      return;
    }
    setPhase('waiting');
  }

  function current() {
    const state = store.getSnapshot();
    return state.conn === 'ready' && state.config?._revision === base.saved._revision &&
      state.configDraft === (base.doc === base.saved ? null : base.doc) &&
      (!first || (state.agentId === 'default' && state.health?.needs_model_setup));
  }

  async function submit() {
    if (busy || finished) return;
    let setup;
    try {
      setup = buildModelSetup(base.doc, base.saved, form);
      if (first) {
        const invalid = modelSaveError(setup.next, base.saved);
        if (invalid) throw new Error(invalid);
      }
    } catch (reason) { setError((reason as Error).message); return; }
    if (!current()) { setError(conflict); return; }
    cancelListing();
    setVisible(false);
    setError('');
    if (!verified) {
      const controller = new AbortController();
      request.current = controller;
      setPhase('testing');
      try {
        const response = await API.testProvider(setup.probe, controller.signal);
        if (controller.signal.aborted) return;
        if (response.status !== 'ok' && response.ok !== true) throw new Error(response.message ?? response.error);
      } catch (reason) {
        if (!controller.signal.aborted) {
          setError(connectionError(reason instanceof ApiError ? `${reason.status} ${reason.message}` : String(reason)));
          setPhase('edit');
        }
        return;
      }
      setVerified(true);
    }
    if (!current()) { setError(conflict); setPhase('edit'); return; }
    if (apply) {
      apply(setup.next, setup.probe.provider);
      close();
      store.toast('连接成功，已加入设置草稿。请保存到 config.json5');
      return;
    }
    setPhase('saving');
    if (!await store.saveConfig(setup.next, true)) {
      setError('连接成功，但保存失败。请检查配置版本和写入权限。');
      setPhase('edit');
      return;
    }
    setForm({ ...form, apiKey: '' });
    setPhase('saved');
    await activate();
  }

  function dismiss() {
    if (phase === 'saving' || phase === 'restarting') return;
    request.current?.abort();
    close();
  }

  const submitLabel = phase === 'testing' ? '正在测试…' : phase === 'saving' ? '正在保存…' : verified ? '重试保存'
    : apply ? '测试并应用到草稿' : native ? '测试连接并开始使用' : '测试连接并保存';
  return <Modal title={first ? '配置模型' : '添加模型'} sub={first ? 'BlockCell' : '设置草稿'} width={520} onClose={dismiss}
    footer={<>
      {error && <div className="model-setup-error" role="alert">{error}</div>}
      <button className="btn" disabled={phase === 'saving' || phase === 'restarting'} onClick={dismiss}>
        {finished ? '知道了' : first ? '稍后配置' : '取消'}
      </button>
      <span className="spacer" />
      {finished ? native && <button className="btn primary" disabled={busy} onClick={() => void activate()}>
        {busy ? '正在连接…' : connected ? '重启网关' : '重试连接'}
      </button> : <button className="btn primary" type="submit" form={id} disabled={busy || !connected}>{submitLabel}</button>}
    </>}>
    {finished ? <div className="model-setup-status" role="status">
      <Icon name="i-check" /><strong>模型配置已保存</strong>
      <span>{!native ? '请手动重启外接网关，重新连接后即可使用。' : busy ? '正在等待本地网关重新连接并加载模型…' : '重启本地网关后即可开始对话。'}</span>
    </div> : <form id={id} onSubmit={event => { event.preventDefault(); void submit(); }} autoComplete="off">
      <fieldset className="model-setup" disabled={busy}>
        <div className="setup-modes" role="group" aria-label="接入方式">
          {modes.map(item => <button key={item.id} type="button" aria-pressed={mode === item.id}
            disabled={item.id === 'official' && !official.length}
            onClick={() => switchMode(item.id)}>
            <Icon name={item.icon} />{item.label}
          </button>)}
        </div>
        {presetError && <small>供应商预设读取失败，可以直接填写地址。</small>}
        {mode !== 'custom' && <Dropdown variant="standard" label={mode === 'local' ? '本地服务' : '官方预设'} value={preset}
          searchable={mode === 'official'} items={mode === 'local' ? localPresets.map(item => ({ value: item.name, label: item.label }))
            : official.map(item => ({ value: item.name, label: item.name, detail: item.apiBase }))}
          choose={value => { if (value !== preset) select(mode, (mode === 'local' ? localPresets : official).find(item => item.name === value)); }} />}
        <div className="setup-field">
          <label htmlFor={`${id}-base`}>API 地址</label><small>{protocol}</small>
          <input id={`${id}-base`} className="set-input" data-initial-focus value={form.apiBase} spellCheck={false} inputMode="url"
            placeholder="https://example.com/v1" onChange={event => change({ apiBase: event.target.value })} onBlur={normalize} />
        </div>
        <div className="setup-field">
          <label htmlFor={`${id}-key`}>API Key</label><small>本机兼容接口可留空</small>
          <div className="setup-key">
            <input id={`${id}-key`} className="set-input" type={visible ? 'text' : 'password'} autoComplete="new-password" spellCheck={false}
              placeholder="输入 API 密钥" value={form.apiKey} onChange={event => change({ apiKey: event.target.value })} />
            <button type="button" className="icon-btn" aria-label={visible ? '隐藏密钥' : '显示密钥'} aria-pressed={visible} onClick={() => setVisible(!visible)}><Icon name="i-eye" /></button>
          </div>
        </div>
        <div className="setup-field">
          <label htmlFor={`${id}-model`}>模型 ID</label>
          <button type="button" className="setup-fetch" disabled={listing || !connected} onClick={() => void fetchModels()}><Icon name="i-refresh" />
            {listing ? '获取中…' : models.length ? '刷新列表' : '获取模型列表'}</button>
          <div className="setup-model">
            <input id={`${id}-model`} className="set-input" placeholder="手动输入模型 ID，或从列表选择" spellCheck={false} maxLength={512}
              value={form.model} onChange={event => change({ model: event.target.value })} />
            {!!models.length && <Dropdown variant="standard" label="选择模型" searchable value={form.model} caption={`选择模型 (${models.length})`}
              items={models.map(value => ({ value, label: value }))} choose={model => change({ model })} />}
          </div>
        </div>
        {notice && <small role="status">{notice}</small>}
        <details>
          <summary tabIndex={0}>高级选项</summary>
          <div className="setup-advanced">
            <label>供应商名称<input className="set-input" value={form.provider} maxLength={63} onChange={event => change({ provider: event.target.value })} /></label>
            <div>接口协议<Dropdown variant="standard" label="接口协议" value={form.apiType} choose={apiType => change({ apiType })}
              items={Object.entries(protocols).map(([value, label]) => ({ value, label }))} /></div>
            <label className="setup-proxy">代理地址<input className="set-input" placeholder="留空沿用全局代理" value={form.proxy} onChange={event => change({ proxy: event.target.value })} /></label>
            <label>上下文上限<input className="set-input" inputMode="numeric" value={form.maxContextTokens} placeholder={configString(base.doc, ['agents', 'defaults', 'maxContextTokens'], '默认')}
              onChange={event => change({ maxContextTokens: event.target.value })} /></label>
            <label>最大输出 Token<input className="set-input" inputMode="numeric" value={form.maxTokens} placeholder={configString(base.doc, ['agents', 'defaults', 'maxTokens'], '默认')}
              onChange={event => change({ maxTokens: event.target.value })} /></label>
          </div>
          <small>两项 Token 上限为全局默认值，留空则保持不变。</small>
        </details>
        <small>{!connected ? '网关连接已断开，请等待重连。' : <>测试将发送一条简短请求，可能产生费用。{first ? native ? '成功后自动保存并重启本地网关。' : '成功后保存，需手动重启外接网关。' : pooled ? '成功后加入模型池草稿，原路由保留。' : '成功后设为草稿中的主模型，需另行保存。'}</>}</small>
      </fieldset>
    </form>}
  </Modal>;
}
