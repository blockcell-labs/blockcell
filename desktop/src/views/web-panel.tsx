import { useEffect, useRef, useState } from 'react';
import { SettingRow as Row, Switch } from '../components/fields';
import { Busy, LoadError } from '../components/ui';
import { desktopWeb } from '../lib/api';
import { store } from '../lib/store';
import './web-panel.css';

type Remote = {
  enabled:boolean; running:boolean; configured:boolean; warning:string; port:number; lan:boolean; hours:number;
  automatic:boolean; projects:{id:string; name:string; path:string; shared:boolean}[];
  sessions:{id:string; device:string; created:number}[];
  share?:{address:string;image:string};
};

async function readPassword() {
  const result = await desktopWeb<{password:string}>('reveal');
  if (!result.password) throw new Error('暂时无法读取密码，请重新启动 Desktop。');
  return result.password;
}

export function WebPanel() {
  const [info,setInfo] = useState<Remote>();
  const [edit,setEdit] = useState<''|'enable'|'password'|'projects'>('');
  const [password,setPassword] = useState('');
  const [visible,setVisible] = useState(false);
  const [lan,setLan] = useState(true);
  const [port,setPort] = useState('18791');
  const [automatic,setAutomatic] = useState(false);
  const [selected,setSelected] = useState<string[]>([]);
  const [busy,setBusy] = useState(false);
  const [error,setError] = useState('');
  const [notice,setNotice] = useState('');
  const sequence = useRef(0);

  function close() {
    setEdit(''); setPassword(''); setVisible(false); setNotice(''); setError('');
  }

  async function run(action = 'status', fields:Record<string,unknown> = {}) {
    const request = ++sequence.current;
    setBusy(true); setError(''); setNotice('');
    try {
      const result = await desktopWeb<Remote>(action,fields);
      if (request !== sequence.current) return;
      setInfo(result); close();
      if (action === 'password') setNotice('密码已修改，所有设备需重新登录。');
    } catch (reason) {
      if (request === sequence.current) setError(String(reason));
    } finally { if (request === sequence.current) setBusy(false); }
  }

  useEffect(() => {
    void run();
    return () => { sequence.current++; };
  },[]);

  useEffect(() => {
    if (!visible || edit) return;
    const hide = () => { setPassword(''); setVisible(false); };
    const timer = window.setTimeout(hide,30000);
    window.addEventListener('blur',hide);
    return () => { window.clearTimeout(timer); window.removeEventListener('blur',hide); };
  },[visible,edit]);

  async function reveal(open = false) {
    const request = ++sequence.current;
    setBusy(true); setError('');
    try {
      const value = await readPassword();
      if (request !== sequence.current) return;
      if (open) setEdit('enable');
      setPassword(value); setVisible(true);
    } catch (reason) {
      if (request === sequence.current) setError(String(reason));
    } finally { if (request === sequence.current) setBusy(false); }
  }

  function begin(action:'enable'|'password'|'projects') {
    if (!info) return;
    close(); setLan(info.lan); setPort(String(info.port));
    setSelected(info.projects.filter(project => !info.configured || project.shared).map(project => project.id));
    setAutomatic(info.automatic);
    if (action === 'enable' && !info.configured) return void reveal(true);
    setEdit(action);
    if (action === 'password') { setPassword(`bc-${crypto.randomUUID().replaceAll('-','')}`); setVisible(true); }
  }

  async function copyPassword() {
    try {
      if (password) await navigator.clipboard.writeText(password);
      else if (typeof ClipboardItem !== 'undefined' && navigator.clipboard.write) {
        const text = readPassword().then(value => new Blob([value],{type:'text/plain'}));
        await navigator.clipboard.write([new ClipboardItem({'text/plain':text})]);
      } else await navigator.clipboard.writeText(await readPassword());
      store.toast('密码已复制',undefined,3000);
    } catch { store.toast('复制失败，请显示密码后手动复制'); }
  }

  async function copy(value:string) {
    try { await navigator.clipboard.writeText(value); setNotice('已复制到剪贴板'); }
    catch { setNotice('复制失败，请选中文本手动复制'); }
  }

  async function disable() {
    if (await store.confirmDialog({title:'关闭 Web 远程访问？',body:'已登录的网页将断开连接。正在执行的任务会继续运行。',confirmLabel:'关闭访问',danger:false})) void run('disable');
  }

  if (!info) return error ? <LoadError message={error} onRetry={() => void run()} /> : <Busy label="正在读取远程访问设置…" />;
  const local = `http://127.0.0.1:${info.port}/v2/`;
  const needsPassword = edit === 'password' || (edit === 'enable' && !info.configured);
  const valid = (!needsPassword || password.trim().length >= 12) && (edit !== 'enable' || (/^\d+$/.test(port) && Number(port)>=1024 && Number(port)<=65535));
  const save = () => {
    if (edit === 'password') return run(edit,{password});
    if (edit === 'projects') return run(edit,{selected,automatic});
    return run('enable',{lan,port:Number(port),selected,automatic,...(needsPassword ? {password} : {})});
  };
  return <div className="remote-web">
    <div className="panel">
      <div className="panel-head"><b>Web 远程访问</b><button className="btn" disabled={busy || !!edit} onClick={() => void run()}>刷新状态</button></div>
      <div className="panel-body">
        <Row title={info.running ? '服务运行中' : '启用 Web 远程访问'} desc={info.running ? '随 Desktop 启动，完全退出后停止。' : '通过浏览器向本机智能体交代任务，关掉网页后也可继续执行。'}
          right={<Switch label="启用 Web 远程访问" on={info.running} disabled={busy || !!edit} onToggle={() => info.running ? void disable() : begin('enable')} />} />
        {info.warning && <div role="alert">{info.warning} <button className="btn" disabled={busy} onClick={() => void run('disable')}>取消自动启动</button></div>}
        {info.running && <div className="remote-address">
          <div>
            {info.share && <><b>局域网访问</b><div><code>{info.share.address}</code><button className="btn" onClick={() => void copy(info.share!.address)}>复制</button></div></>}
            <b>本机访问</b><div><code>{local}</code><button className="btn" onClick={() => void copy(local)}>复制</button></div>
            <p className="hint">{info.share ? '手机连接同一可信网络后扫码登录。HTTP 未加密，二维码不包含密码。' : '仅限当前电脑使用。'}</p>
          </div>
          {info.share && <img src={info.share.image} alt="Web 远程访问二维码" />}
        </div>}
        {info.configured && !edit && <fieldset className="remote-password" disabled={busy}><b>登录密码</b>
          <div><input aria-label="登录密码" type={visible ? 'text' : 'password'} readOnly autoComplete="off" value={visible ? password : '••••••••••••'} />
            <button className="btn" onClick={() => visible ? close() : void reveal()}>{visible ? '隐藏' : '显示'}</button>
            <button className="btn" onClick={() => void copyPassword()}>复制密码</button>
            <button className="btn" onClick={() => begin('password')}>修改密码</button>
          </div>
          <p className="hint">登录有效期 {info.hours / 24} 天 · 与命令行启动的 Web 端共用密码</p>
        </fieldset>}
        {info.running && !edit && <Row title="共享项目" desc={`默认智能体可访问 ${info.projects.filter(project => project.shared).length} 个项目`} right={<button className="btn" disabled={busy} onClick={() => begin('projects')}>管理项目</button>} />}
        {edit && <fieldset disabled={busy}>
          {edit === 'enable' && <>
            <Row title="允许局域网访问" desc={lan ? 'HTTP 未加密。仅在可信网络开启，切勿直接映射到公网。' : '只允许本机浏览器访问。'} right={<Switch label="允许局域网访问" on={lan} onToggle={() => setLan(!lan)} />} />
            <details><summary>高级设置</summary>
              <Row title="访问端口" desc="1024–65535" right={<input aria-label="访问端口" inputMode="numeric" maxLength={5} value={port} onChange={event => setPort(event.target.value)} />} />
            </details>
          </>}
          {needsPassword && <div className="remote-password"><b>{edit === 'password' ? '新登录密码' : '登录密码'}</b>
            <div><input aria-label="登录密码" autoComplete="new-password" type={visible ? 'text' : 'password'} value={password} onChange={event => setPassword(event.target.value)} />
              <button className="btn" onClick={() => setVisible(!visible)}>{visible ? '隐藏' : '显示'}</button>
              <button className="btn" disabled={!password} onClick={() => void copyPassword()}>复制密码</button>
            </div>
            <p className="hint">至少 12 个字符，登录有效期 7 天。确认后密码将以明文保存在本机 config.json5 中。{edit === 'password' && '修改后所有设备将退出登录。'}</p>
          </div>}
          {(edit === 'enable' || edit === 'projects') && <>
            <Row title={`共享已信任的项目 · ${selected.length}/${info.projects.length}`} desc="只共享勾选的项目。默认智能体可读写文件，工具操作仍遵循审批规则。" right={<button className="btn" disabled={!info.projects.length} onClick={() => setSelected(selected.length === info.projects.length ? [] : info.projects.map(project => project.id))}>{selected.length === info.projects.length ? '取消全选' : '全选'}</button>} />
            <div className="remote-projects">{info.projects.map(project => <label key={project.id} title={project.path}><input type="checkbox" checked={selected.includes(project.id)} onChange={event => setSelected(event.target.checked ? [...selected,project.id] : selected.filter(id => id !== project.id))} />{info.projects.some(other => other.name === project.name && other.id !== project.id) ? project.path : project.name}</label>)}</div>
            <Row title="自动共享以后新信任的项目" desc="只读项目和临时信任项目不会自动共享。" right={<Switch label="自动共享以后新信任的项目" on={automatic} onToggle={() => setAutomatic(!automatic)} />} />
          </>}
          {edit === 'enable' && <p className="hint">登录者可使用智能体，查看会话、工作区文件和共享项目。仅向可信人员提供密码。</p>}
          <div className="remote-actions"><button className="btn" onClick={close}>取消</button><button className="btn primary" disabled={!valid || busy} onClick={() => void save()}>{busy ? '正在处理…' : edit === 'enable' ? '确认开启' : '保存修改'}</button></div>
        </fieldset>}
        {error && <p role="alert">{error}</p>}
        {notice && <p role="status" className="hint">{notice}</p>}
      </div>
    </div>
    {info.running && !edit && <div className="panel"><div className="panel-head"><b>已登录设备 · {info.sessions.length}</b>
      {!!info.sessions.length && <button className="btn" disabled={busy} onClick={() => void run('revoke',{id:'all'})}>退出全部设备</button>}</div>
      <div className="panel-body">{info.sessions.length ? info.sessions.map(session => <Row key={session.id} title={session.device || '浏览器'} desc={`登录于 ${new Date(session.created).toLocaleString()}`} right={<button className="btn" disabled={busy} onClick={() => void run('revoke',{id:session.id})}>退出登录</button>} />) : <p className="hint">暂无已登录设备</p>}</div>
    </div>}
  </div>;
}
