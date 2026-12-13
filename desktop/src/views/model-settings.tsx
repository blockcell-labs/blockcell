import { useEffect, useRef, useState } from 'react';
import { SettingRow as Row } from '../components/fields';
import { API, type ConfigDocument, type ProviderPreset } from '../lib/api';
import { configString, editPrimary, effectiveModel, keyMask, protocols, providerNames, providerProbe, withConfigValue } from '../lib/config';

function connectionError(message: string): string {
  if (/401|403|api[_ ]?key|unauthorized|authentication/i.test(message)) return '认证失败，请检查 API 密钥及访问权限';
  if (/404|model not found|unknown model/i.test(message)) return '未找到模型或接口，请核对模型名称和地址';
  if (/429|quota/i.test(message)) return '请求受限，请检查额度或稍后重试';
  if (/timeout|timed out|超时/i.test(message)) return '连接超时，请检查网络和代理';
  return '连接失败，请核对协议、地址和服务运行状态';
}

export function ModelSettings({ doc, saved, disabled, onChange }: {
  doc: ConfigDocument; saved: ConfigDocument; disabled: boolean; onChange: (next: ConfigDocument) => void;
}) {
  const [presets, setPresets] = useState<ProviderPreset[]>([]);
  const [presetError, setPresetError] = useState(false);
  const [adding, setAdding] = useState(false);
  const [name, setName] = useState('');
  const [result, setResult] = useState('');
  const [testing, setTesting] = useState(false);
  const sequence = useRef(0);
  const { model, provider, index } = effectiveModel(doc);
  const names = providerNames(doc);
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
    setTesting(false);
    return () => { sequence.current++; };
  }, [doc, saved]);

  function choose(value: string) {
    const next = editPrimary(doc, 'provider', value);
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
    try { body = providerProbe(doc, saved); }
    catch (error) { setResult((error as Error).message); return; }
    const request = ++sequence.current;
    setTesting(true);
    setResult('');
    try {
      const response = await API.testProvider(body);
      if (sequence.current === request) setResult(response.status === 'ok' || response.ok === true
        ? `连接成功：${provider} · ${model}。测试不会保存设置，修改后请保存并重启网关。` : connectionError(response.message ?? response.error ?? ''));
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
      desc={index >= 0 ? '按优先级和权重选取，保留其余路由' : '填写服务端提供的模型 ID'}
      right={<input className="set-input" aria-label="主模型" value={model} placeholder="模型 ID"
        onChange={event => onChange(editPrimary(doc, 'model', event.target.value))} />} />
    <Row title="供应商" desc={presetError ? '预设读取失败，可手动添加' : '选择已配置服务或网关预设'} right={<>
      <select className="set-select" aria-label="模型供应商" value={provider} onChange={event => choose(event.target.value)}>
        {index < 0 && <option value="">自动推断</option>}
        {provider && !names.includes(provider) && <option value={provider} disabled>{provider}（未配置）</option>}
        {names.map(item => <option key={item}>{item}</option>)}
        <optgroup label="可添加的预设">{presets.filter(item => !names.includes(item.name)).map(item =>
          <option value={item.name} key={item.name}>{item.name}</option>)}</optgroup>
      </select>
      <button className="btn" onClick={() => setAdding(!adding)}>{adding ? '取消' : '自定义'}</button>
    </>} />
    {adding && <Row title="新供应商" desc="唯一名称，使用字母、数字、横线或下划线" right={<>
      <input className="set-input" aria-label="新供应商名称" value={name} onChange={event => setName(event.target.value)} />
      <button className="btn" disabled={!valid} onClick={() => { choose(custom); setAdding(false); setName(''); }}>添加</button>
    </>} />}
    {provider && names.includes(provider) && <>
      <Row title="接口协议" desc="同名供应商的其他模型也会使用此配置" right={
        <select className="set-select" aria-label="接口协议" value={protocol} onChange={event => patch('apiType', event.target.value)}>
          {Object.entries(protocols).map(([value, label]) => <option key={value} value={value}>{label}</option>)}
        </select>} />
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
  </fieldset>;
}
