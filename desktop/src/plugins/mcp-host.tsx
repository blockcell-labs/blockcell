import { useEffect, useState } from 'react';
import { McpAccess } from '../components/mcp-access';
import { Modal } from '../components/ui';
import { sdkPermission } from './catalog-model';
import { desktopMcp } from '../lib/api';
import type { Definition, Directory } from '../lib/mcp';
import { onTauriEvent } from '../lib/tauri';
import { store } from '../lib/store';
import { McpDialog } from '../views/mcp-dialog';
import '../views/skills-tools.css';

type Request = {
  temporary?: boolean;
  id: string; agent: string; plugin: string; pluginId: string; address: string;
  kind: 'permissions' | 'sessionTool' | 'settings' | 'reconnect' | 'sdk' | 'once' | 'confirm' | 'secret';
};

async function answer(id: string, accepted: boolean, secret?: string) {
  const { invoke } = await import('@tauri-apps/api/core');
  await invoke('answer_plugin_mcp', { id, accepted, secret });
}

export function PluginMcpHost() {
  const [request, setRequest] = useState<Request>();
  useEffect(() => onTauriEvent<string>('plugin://permissions-changed', agent => {
    if (store.getSnapshot().agentId === agent) void store.managePackages({kind:'list'});
  }), []);
  useEffect(() => onTauriEvent<Request>('plugin://mcp-request', next => {
    const app = store.getSnapshot();
    if (app.agentId !== next.agent || app.plugins.safeMode || document.querySelector('[aria-modal="true"]')) {
      void answer(next.id, false).catch(() => {});
      return;
    }
    setRequest(next);
  }), []);
  useEffect(() => onTauriEvent<string>('plugin://mcp-finished', id => {
    setRequest(previous => previous?.id === id ? undefined : previous);
  }), []);
  if (!request) return null;
  if (['sdk','once','secret','confirm','sessionTool'].includes(request.kind)) return <SdkPrompt key={request.id} request={request} finish={(accepted, secret) => {
    setRequest(undefined);
    void answer(request.id, accepted, secret).catch(() => {});
  }} />;
  return <PluginMcpPrompt key={request.id} request={request} finish={accepted => {
    setRequest(previous => previous?.id === request.id ? undefined : previous);
    void answer(request.id, accepted).catch(() => {});
  }} />;
}

function SdkPrompt({request, finish}: {request: Request; finish: (accepted: boolean, secret?: string) => void}) {
  const [secret, setSecret] = useState('');
  const {kind, address} = request;
  const close = () => finish(false);
  return <Modal title={kind === 'confirm' ? '插件请求确认' : kind === 'secret' ? '配置网站密钥' : '允许插件访问？'} onClose={close} footer={<>
    <span className="spacer" /><button className="btn" data-initial-focus onClick={close}>取消</button>
    {kind === 'secret' && <button className="btn danger" onClick={() => finish(true, '')}>删除密钥</button>}
    <button className="btn primary" disabled={kind === 'secret' && !secret.trim()} onClick={() => finish(true, kind === 'secret' ? secret : undefined)}>
      {kind === 'confirm' ? '确定' : kind === 'secret' ? '保存' : kind === 'once' ? '允许这一次' : request.temporary ? '本次预览允许' : '允许并记住'}
    </button>
  </>}>
    <div className="confirm-body">
      <b>{request.plugin} · {request.agent}</b><p>{request.pluginId}</p>
      {kind === 'secret' ? <><p>仅向 {address} 发送 Bearer 密钥。{request.temporary ? '仅保留在本次预览内存中，关闭后清除。' : '密钥保存在系统钥匙串，不写入插件包。'}</p>
        <input className="input" aria-label="网站密钥" autoComplete="off" type="password" maxLength={4096} value={secret} onChange={event => setSecret(event.target.value)} /></> :
        <p style={{overflowWrap:'anywhere'}}>{kind === 'confirm' ? address : sdkPermission(address)}</p>}
      {kind === 'sdk' && <p>{request.temporary ? '仅在本次预览生效，关闭窗口后自动撤销。' : '仅在当前工作区生效，可在插件详情中撤销。'}</p>}
      {kind === 'sessionTool' && <p>仅允许此插件在本次预览中使用上述只读工具，不更改智能体的长期权限。关闭预览后失效。</p>}
    </div>
  </Modal>;
}

function PluginMcpPrompt({ request, finish }: { request: Request; finish: (accepted: boolean) => void }) {
  const { kind, agent, plugin } = request;
  const [directory, setDirectory] = useState<Directory>();
  const [draft, setDraft] = useState<Definition>();
  const [error, setError] = useState('');
  const [busy, setBusy] = useState(false);
  const [, name, tool] = request.address.split(':');
  const label = name === 'locknote' ? 'Locknote' : name;
  const close = () => finish(false);
  const saved = () => finish(true);
  useEffect(() => {
    let active = true;
    async function load() {
      const data = await desktopMcp<Directory>('list');
      const server = data.servers.find(item => item.name === name);
      if (kind !== 'settings' && !server) throw Error('服务配置已变化，请重试。');
      if (kind === 'settings') {
        const definition = server ? await desktopMcp<Definition>('read', { name, version: data.version })
          : { name, type: 'streamable-http' as const, url: name === 'locknote' ? 'http://127.0.0.1:7420/mcp' : '' };
        if (active) setDraft(definition);
      }
      if (active) setDirectory(data);
    }
    void load().catch(reason => { if (active) setError(String(reason)); });
    return () => { active = false; };
  }, [kind, name]);
  const server = directory?.servers.find(item => item.name === name);
  if (kind === 'permissions' && directory) return <McpAccess chat service={name} suggestedTool={tool} agentId={agent} data={directory} close={close} saved={saved} />;
  if (kind === 'settings' && directory && draft) return <McpDialog data={directory} panel={{type:'editor', draft, editing:!!server, fixedName:true}} open={close} saved={saved} />;
  async function connect() {
    if (!directory || !server || busy) return;
    setBusy(true);
    try {
      await desktopMcp(server.enabled ? 'connect' : 'toggle', {name, version:directory.version, enabled:true});
      saved();
    } catch (reason) { setError(String(reason)); setBusy(false); }
  }
  return <Modal title={`${label} 服务`} onClose={close} footer={<>
    <span className="spacer" /><button className="btn" data-initial-focus onClick={close}>取消</button>
    {kind === 'reconnect' && server && <button className="btn primary" disabled={busy} onClick={connect}>{busy ? '正在处理…' : server.enabled ? '重新连接' : '启用服务'}</button>}
  </>}>
    <div className="confirm-body">
      {server ? <p>「{plugin}」请求{server.enabled ? '重新连接' : '启用'} {label} 服务。此操作会影响使用该服务的其他会话。{request.temporary && '关闭预览不会撤销此操作。'}</p> : !error && '正在读取配置…'}
      {error && <p role="alert" className="mcp-error">{error}</p>}
    </div>
  </Modal>;
}
