import { Dropdown } from '../components/Dropdown';
import { useEffect, useId, useRef, useState } from 'react';
import { Icon } from '../components/icons';
import { SettingRow as Row } from '../components/fields';
import { API, type ConfigDocument, type ProviderPreset } from '../lib/api';
import { Modal } from '../components/ui';
import { configString, editPrimary, effectiveModel, keyMask, preferModel, protocols, providerConnection, providerNames, providerProbe, selectedModels, selectModels, withConfigValue } from '../lib/config';

function PreferredModel({ doc, provider, model, onChange }: {
  doc: ConfigDocument; provider: string; model: string; onChange: (next: ConfigDocument) => void;
}) {
  const id = useId();
  const input = useRef<HTMLInputElement>(null);
  const [open, setOpen] = useState(false);
  const [active, highlight] = useState(-1);
  const [edit, setEdit] = useState<{ base: ConfigDocument; value: string }>();
  const base = edit?.base ?? doc;
  const options = selectedModels(base, provider);
  const expanded = open && options.length > 0;
  function close() {
    setOpen(false);
    highlight(-1);
    setEdit(undefined);
  }
  function choose(value: string) {
    onChange(preferModel(base, provider, value));
    close();
  }
  return <div className="preferred-model">
    <input ref={input} className="set-input" role="combobox" aria-label="主模型" aria-expanded={expanded}
      aria-controls={expanded ? id : undefined} aria-activedescendant={expanded && active >= 0 ? `${id}-${active}` : undefined}
      autoComplete="off" spellCheck={false} value={edit?.value ?? model} placeholder="选择或输入模型 ID" maxLength={512}
      onFocus={event => { event.target.select(); setOpen(true); }} onClick={() => setOpen(true)} onBlur={close}
      onChange={event => {
        const value = event.target.value;
        setEdit({ base, value });
        setOpen(false);
        highlight(-1);
        onChange(preferModel(base, provider, value));
      }}
      onKeyDown={event => {
        if (event.nativeEvent.isComposing) return;
        if (options.length && (event.key === 'ArrowDown' || event.key === 'ArrowUp')) {
          event.preventDefault();
          const next = event.key === 'ArrowDown' ? (active + 1) % options.length : active <= 0 ? options.length - 1 : active - 1;
          setOpen(true);
          highlight(next);
          requestAnimationFrame(() => document.getElementById(`${id}-${next}`)?.scrollIntoView({ block: 'nearest' }));
        } else if (event.key === 'Enter') {
          event.preventDefault();
          if (expanded && active >= 0) choose(options[active]);
          else close();
        } else if (event.key === 'Escape') {
          event.preventDefault();
          if (edit) onChange(base);
          close();
        }
      }} />
    {!!options.length && <button type="button" className="icon-btn" tabIndex={-1} aria-label="展开已选模型"
      onMouseDown={event => event.preventDefault()} onClick={() => { input.current?.focus(); setOpen(!open); highlight(-1); }}>
      <Icon name="i-chev-d" /></button>}
    {expanded && <div role="listbox" aria-label="已选模型" id={id}>
      {options.map((option, position) => <button key={option} id={`${id}-${position}`} type="button" tabIndex={-1}
        role="option" aria-selected={model === option} className={active === position ? 'active' : ''}
        onMouseDown={event => event.preventDefault()} onClick={() => choose(option)}>
        <span>{option}</span>{model === option && <Icon name="i-check" />}
      </button>)}
    </div>}
  </div>;
}

function ModelPicker({ doc, saved, provider, close, apply }: {
  doc: ConfigDocument; saved: ConfigDocument; provider: string; close: () => void; apply: (models: string[]) => void;
}) {
  const [selected, setSelected] = useState(() => selectedModels(doc, provider));
  const [models, setModels] = useState<string[]>([]);
  const [query, setQuery] = useState('');
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState('');
  const [attempt, retry] = useState(0);
  useEffect(() => {
    const controller = new AbortController();
    setLoading(true);
    setError('');
    async function load() {
      let body;
      try { body = providerConnection(doc, saved, provider); }
      catch (reason) { setError((reason as Error).message); return; }
      try {
        const response = await API.providerModels(body, controller.signal);
        if (controller.signal.aborted) return;
        if (!Array.isArray(response.models)) setError(response.error || '未能获取模型列表');
        else setModels(response.models);
      } catch {
        if (!controller.signal.aborted) setError('获取失败，请检查连接和接口地址');
      }
    }
    void load().finally(() => { if (!controller.signal.aborted) setLoading(false); });
    return () => controller.abort();
  }, [doc, saved, provider, attempt]);
  const search = query.trim();
  const options = new Set([...selectedModels(doc, provider), ...models, ...selected]);
  const visible = [...options].filter(model => model.toLowerCase().includes(search.toLowerCase()));
  return <Modal title="选择模型" sub={`${provider} · 已选 ${selected.length} 个`} width={520} onClose={close} footer={<>
    <button className="btn" onClick={close}>取消</button>
    <button className="btn primary" disabled={!selected.length} onClick={() => apply(selected)}>{doc === saved ? '应用选择并保存' : '应用选择'}</button>
  </>}>
    <div className="model-picker">
      <input className="set-input" aria-label="搜索模型" value={query} maxLength={512} placeholder="搜索或输入完整模型 ID" onChange={event => setQuery(event.target.value)} />
      {loading ? <span role="status">正在获取模型…</span> : error ? <div role="alert">{error} <button className="btn" onClick={() => retry(attempt + 1)}>重试</button></div>
        : !models.length && <span>接口未返回模型，可手动添加。</span>}
      {search && !options.has(search) && <button className="btn" onClick={() => { setSelected([...selected, search]); setQuery(''); }}>添加此模型 ID</button>}
      <div className="model-options">{visible.map(model => <label key={model}>
        <input type="checkbox" checked={selected.includes(model)} onChange={event => setSelected(event.target.checked ? [...selected, model] : selected.filter(item => item !== model))} />
        {model}
      </label>)}</div>
      <span>{doc === saved ? '保存后可立即在会话模型下拉框中选择。' : '已有其他设置草稿。应用后请点击「保存到 config.json5」，再返回会话选择模型。'}</span>
    </div>
  </Modal>;
}

function connectionError(message: string): string {
  if (/401|403|api[_ ]?key|unauthorized|authentication/i.test(message)) return '认证失败，请检查 API 密钥及访问权限';
  if (/404|model not found|unknown model/i.test(message)) return '未找到模型或接口，请核对模型名称和地址';
  if (/429|quota/i.test(message)) return '请求受限，请检查额度或稍后重试';
  if (/timeout|timed out|超时/i.test(message)) return '连接超时，请检查网络和代理';
  return '连接失败，请核对协议、地址和服务运行状态';
}

export function ModelSettings({ doc, saved, disabled, onChange, onApply }: {
  doc: ConfigDocument; saved: ConfigDocument; disabled: boolean; onChange: (next: ConfigDocument) => void;
  onApply: (next: ConfigDocument) => void;
}) {
  const [presets, setPresets] = useState<ProviderPreset[]>([]);
  const [presetError, setPresetError] = useState(false);
  const [adding, setAdding] = useState(false);
  const [name, setName] = useState('');
  const [result, setResult] = useState('');
  const [success, setSuccess] = useState('');
  const [testing, setTesting] = useState(false);
  const sequence = useRef(0);
  const names = providerNames(doc);
  const [editing, setEditing] = useState<string>();
  const [picking, setPicking] = useState(false);
  const pooled = effectiveModel(doc).index >= 0;
  const { model, provider, index } = effectiveModel(doc, pooled && editing && names.includes(editing) ? editing : undefined);
  const initial = effectiveModel(saved);
  const configured = providerNames(saved);
  const setup = !initial.model.trim() || !configured.length || (initial.provider && !configured.includes(initial.provider));
  const local = presets.find(item => item.name === 'ollama' && item.apiType === 'ollama');
  const preset = presets.find(item => item.name === provider);
  const path = ['providers', provider];
  const protocol = configString(doc, [...path, 'apiType'], 'openai');
  const key = configString(doc, [...path, 'apiKey']);
  const stored = key === keyMask;
  const custom = name.trim();
  const valid = /^[a-zA-Z0-9][a-zA-Z0-9_-]{0,62}$/.test(custom) &&
    !['constructor', 'prototype', ...names].includes(custom);

  useEffect(() => {
    let active = true;
    API.providerPresets().then(items => {
      if (!Array.isArray(items)) throw new Error();
      if (active) setPresets(items.filter(item => Object.hasOwn(protocols, item.apiType)));
    }).catch(() => { if (active) setPresetError(true); });
    return () => { active = false; };
  }, []);

  useEffect(() => {
    setResult('');
    setSuccess('');
    setTesting(false);
    return () => { sequence.current++; };
  }, [doc, saved, provider]);

  function choose(value: string) {
    setEditing(value);
    let next = pooled ? doc : editPrimary(doc, 'provider', value);
    if (!pooled && provider && value && provider !== value) next = editPrimary(next, 'model', '');
    if (!value || names.includes(value)) return onChange(next);
    const selected = presets.find(item => item.name === value);
    onChange(withConfigValue(next, ['providers', value], {
      apiType: selected?.apiType ?? 'openai', apiBase: selected?.apiBase ?? '', apiKey: '',
    }));
  }

  function patch(field: string, value: string) {
    const next = withConfigValue(doc, [...path, field], value);
    onChange(field !== 'apiKey' && key && !stored ? withConfigValue(next, [...path, 'apiKey'], '') : next);
  }

  async function test() {
    let body;
    try { body = providerProbe(doc, saved, { model, provider, index }); }
    catch (error) { setResult((error as Error).message); return; }
    const request = ++sequence.current;
    setTesting(true);
    setResult('');
    try {
      const response = await API.testProvider(body);
      if (sequence.current !== request) return;
      if (response.status === 'ok' || response.ok === true) setSuccess(`${provider} · ${model}`);
      else setResult(connectionError(response.message ?? response.error ?? ''));
    } catch (error) {
      if (sequence.current === request) setResult(connectionError(String(error)));
    } finally {
      if (sequence.current === request) setTesting(false);
    }
  }

  return <fieldset className="model-settings" disabled={disabled}>
    {setup && <div className="setup-guide">
      <b>{!provider || !names.includes(provider) ? '第一步 · 选择供应商' : '第二步 · 核对模型 ID 和连接信息'}</b>
      <span>云端服务请从下方选择预设或添加自定义接口。本机 Ollama 请填写已下载的模型名。</span>
      {local && !names.includes(local.name) && <button className="btn" onClick={() => choose(local.name)}>本机 Ollama</button>}
    </div>}
    <Row title={index >= 0 ? `模型池首选项 #${index + 1}` : '主模型'}
      desc={index >= 0 ? '从已勾选的模型中选择，也可直接输入新模型 ID' : '直接输入模型 ID，或点击获取后勾选'}
      right={<><PreferredModel key={provider} doc={doc} provider={provider} model={model} onChange={onChange} />
        <button className="btn" disabled={!provider || testing} onClick={() => setPicking(true)}>获取</button></>} />
    {pooled && <p>当前供应商：{selectedModels(doc, provider).join('、') || '尚未添加模型'}。保存后可立即在会话中选择，自动路由重启网关后更新。</p>}
    {picking && <ModelPicker doc={doc} saved={saved} provider={provider} close={() => setPicking(false)}
      apply={models => { onApply(selectModels(doc, provider, models)); setPicking(false); }} />}
    <Row title="供应商" desc={presetError ? '预设读取失败，可手动添加' : '选择已配置服务或网关预设'} right={<>
      <Dropdown variant="standard" label="模型供应商" value={provider} choose={choose} searchable={names.length + presets.length > 7} items={[
        ...(!pooled ? [{ value: '', label: '自动推断' }] : []),
        ...(provider && !names.includes(provider) ? [{ value: provider, label: `${provider}（未配置）`, disabled: true }] : []),
        ...names.map(value => ({ value, label: value })),
        ...presets.filter(item => !names.includes(item.name) && item.name !== provider).map(item => ({ value: item.name, label: item.name, group: '可添加的预设' })),
      ]} />
      <button className="btn" onClick={() => setAdding(!adding)}>{adding ? '取消' : '自定义'}</button>
    </>} />
    {adding && <Row title="新供应商" desc="唯一名称，使用字母、数字、横线或下划线" right={<>
      <input className="set-input" aria-label="新供应商名称" value={name} onChange={event => setName(event.target.value)} />
      <button className="btn" disabled={!valid} onClick={() => { choose(custom); setAdding(false); setName(''); }}>添加</button>
    </>} />}
    {provider && names.includes(provider) && <>
      <Row title="接口协议" desc="同名供应商的其他模型也会使用此配置" right={
        <Dropdown variant="standard" label="接口协议" value={protocol} choose={value => patch('apiType', value)}
          items={Object.entries(protocols).map(([value, label]) => ({ value, label }))} />} />
      <Row title="接口地址" desc="填写 API 根地址，不含密钥" right={
        <input className="set-input" aria-label="接口地址" value={configString(doc, [...path, 'apiBase'])}
          placeholder={preset?.apiBase ?? 'https://…'} onChange={event => patch('apiBase', event.target.value)} />} />
      <Row title="API 密钥" desc={stored ? '留空保留原值，更换地址需重新输入' : 'Ollama 和本机 OpenAI 接口可留空'} right={<>
        <input type="password" autoComplete="new-password" className="set-input" aria-label="API 密钥"
          value={stored ? '' : key} placeholder={stored ? '保留原值' : '输入密钥'} onChange={event => patch('apiKey', event.target.value)} />
        {stored && <button className="btn" onClick={() => patch('apiKey', '')}>清空</button>}
      </>} />
    </>}
    <Row title="连通性测试" desc={provider ? '按草稿发送短请求，可能计费，不保存配置' : '请先指定供应商以测试连接'}
      right={<button className="btn" disabled={testing || !provider} onClick={() => void test()}>{testing ? '测试中…' : '测试连接'}</button>} />
    {result && <p role="status">{result}</p>}
    {success && <Modal title="连接成功" width={380} onClose={() => setSuccess('')}
      footer={<button className="btn primary" onClick={() => setSuccess('')}>知道了</button>}>
      <div className="model-test-success"><Icon name="i-check" /><strong>{success}</strong></div>
      <p>模型已正常响应。{doc !== saved && '本次测试不会保存设置，修改后请记得保存。'}</p>
    </Modal>}
  </fieldset>;
}
