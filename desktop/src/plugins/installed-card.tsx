import { useState } from 'react';
import { createPortal } from 'react-dom';
import { ActionMenu } from '../components/page-actions';
import { ContextTarget } from '../components/context-menu';
import { Modal } from '../components/ui';
import { PluginDetails } from './details';
import { PluginBadge } from './plugin-icon';
import { recentAction, returnToPluginProject } from '../features/project/navigator';
import { formatBytes } from '../lib/format';
import { store, useApp } from '../lib/store';
import { packageStatus, permissionGroups, sourceLabels, type PluginUpdate } from './catalog-model';
import { eventLabel, recoveryHint, runtimeRepair } from './diagnostics';
import type { InstalledPackage, PackageAction } from './packages';

type LocalAction = Extract<PackageAction, { id: string; revision: string }>['kind'];

export function InstalledCard({ item, update }: { item: InstalledPackage; update?: PluginUpdate }) {
  const [dialog, show] = useState<'details' | 'logs' | null>(null);
  const { agentId, plugins, packageBusy, openingPackage, retainedData } = useApp();
  const { manifest, revision, previous, runnable, enabled, failures, exits, source, events = [] } = item;
  const { id, capabilities } = manifest;
  const status = packageStatus(item, plugins.safeMode);
  const stopped = failures >= 3 || exits >= 3;
  const hint = recoveryHint(item);
  const project = source === 'project' && item.origin?.agent === agentId;
  const storage = capabilities.some(name => ['storage.private','fs.private','db.sqlite'].includes(name));
  const recoverable = retainedData.filter(entry => entry.revision === revision).length;
  const run = (kind: Exclude<LocalAction, 'restoreData' | 'setGrant'>) => void store.managePackages({ kind, id, revision });
  const groups = permissionGroups(capabilities);
  const close = () => show(null);
  const sourceLabel = source === 'project' && item.adapted ? '本地改编' : sourceLabels[source];
  const incident = item.restriction || (stopped ? (exits >= 3 ? '累计异常退出 3 次，已自动停用' : '连续启动失败 3 次，已自动停用') : events[0] ? eventLabel(events[0]) : '启动异常');
  const label = `${manifest.name} 更多操作`;
  const actions = <>
    <button role="menuitem" onClick={() => show('details')}>插件详情与权限</button>
    <button role="menuitem" disabled={packageBusy} onClick={() => run('showFolder')}>打开安装目录</button>
    {project && item.origin && <button role="menuitem" onClick={() => void recentAction(item.origin!.recent, 'reveal').catch(reason => store.toast(String(reason)))}>打开源码目录</button>}
    {!project && runnable && source !== 'unknown' && source !== 'project' && <button role="menuitem" disabled={packageBusy || plugins.safeMode} onClick={() => store.startPluginEdit(item)}>在对话中改编</button>}
    {enabled && runnable && !plugins.safeMode && manifest.commands?.some(command => command.id === 'settings') &&
      <button role="menuitem" disabled={packageBusy} onClick={() => void store.managePackages({ kind: 'open', id, revision, command: 'settings' })}>插件设置</button>}
    {project && <button role="menuitem" disabled={packageBusy} onClick={() => returnToPluginProject(item)}>{runtimeRepair(item) ? '回到对话修复' : '回到对话修改'}</button>}
    {runnable && !plugins.safeMode && <button role="menuitem" disabled={packageBusy} title="替换当前插件窗口，使用临时数据和单独授权" onClick={() => run('previewInstalled')}>隔离预览</button>}
    <button role="menuitem" onClick={() => show('logs')}>查看运行日志</button>
    {previous && <button role="menuitem" disabled={packageBusy} onClick={() => run('rollback')}>回滚至 {previous}</button>}
    <button role="menuitem" disabled={packageBusy || source === 'unknown'} onClick={() => run('export')}>导出 ZIP</button>
    <button role="menuitem" className="danger" disabled={packageBusy} onClick={() => run('remove')}>卸载</button>
  </>;
  const menu = <ActionMenu label={label}>{actions}</ActionMenu>;
  return <>
    <ContextTarget label={label} menu={actions}><article className={`panel plugin-entry installed-card${status.attention ? ' needs-attention' : ''}`}>
      <div className="plugin-heading">
        <PluginBadge manifest={manifest} />
        <div>
          <button className="plugin-name" data-context-target title={manifest.name} onClick={() => show('details')}>{manifest.name}</button>
          <p title={sourceLabel}>v{manifest.version} · {source === 'project' ? sourceLabel : manifest.author}</p>
        </div>
        {runnable && !stopped && <button role="switch" className={`switch${enabled ? ' on' : ''}`} aria-checked={enabled}
          aria-label={`启用${manifest.name}`} disabled={packageBusy || plugins.safeMode} onClick={() => run(enabled ? 'disable' : 'enable')} />}
      </div>
      <p className="plugin-description">{manifest.description}</p>
      <div className="plugin-footer">
        {status.attention ? <button className="plugin-issue" title={incident} onClick={() => show('logs')}>{status.label} · 查看原因</button>
          : update ? <button className="btn" disabled={packageBusy} onClick={() => void store.managePackages(update.action)}>更新至 v{update.action.version}</button>
          : <span className={status.tone === 'active' ? 'available' : ''}>{status.label}</span>}
        {runnable && !plugins.safeMode && (enabled && !stopped ?
          <button className="btn primary" disabled={packageBusy && (!openingPackage || openingPackage === id)} onClick={() => run('open')}>
            {openingPackage === id ? '正在启动…' : status.attention ? '重试打开' : '打开'}
          </button> : <button className="btn" disabled={packageBusy} onClick={() => run('enable')}>{stopped ? '重新启用' : '启用'}</button>)}
        {menu}
      </div>
    </article></ContextTarget>
    {dialog === 'logs' && createPortal(<Modal title="运行日志" sub={manifest.name} width={560} onClose={close} footer={<>
      {events.length > 0 && <button className="btn danger" data-skip-focus disabled={packageBusy} onClick={() => { close(); run('clearDiagnostics'); }}>清空运行记录</button>}
      <span className="spacer" />
      <button className="btn" disabled={packageBusy} onClick={() => run('exportDiagnostics')}>导出诊断报告</button>
    </>}>
      {status.attention && <div className="plugin-incident" role="status">
        <b>{incident}</b>{hint && <p>{hint}</p>}
        <div className="plugin-actions">
          {project && <button className="btn" disabled={packageBusy} onClick={() => returnToPluginProject(item)}>回到对话修复</button>}
          {previous && <button className="btn" disabled={packageBusy} onClick={() => { close(); run('rollback'); }}>回滚至 {previous}</button>}
        </div>
      </div>}
      <section className="plugin-diagnostics">
        <b>运行诊断</b>
        {(failures > 0 || exits > 0) && <p>连续启动失败 {failures}/3 · 本次启用后异常退出 {exits}/3</p>}
        {events.length ? <ol>{events.map((event, index) => <li key={`${event.at}-${index}`}>
          <time>{new Date(event.at * 1000).toLocaleString()}</time><span>{eventLabel(event)}</span>
        </li>)}</ol> : <p className="plugin-log-empty">当前版本暂无运行记录。</p>}
        <p>报告含插件标识、版本、来源、运行状态、故障计数和最近 20 条事件时间，不含源码、私有数据或搜索内容。</p>
      </section>
    </Modal>, document.body)}
    {dialog === 'details' && <PluginDetails manifest={manifest} source={sourceLabel} status={status.label} close={close}
      changes={update?.changes} digest={item.digest}
      permissions={groups.length > 0 && <section className="plugin-permission-list">
        <h3>访问权限 · 当前工作区</h3>
        {groups.flatMap(group => group.keys.map(key => {
          const granted = !!item.grants?.includes(key);
          const detail = key.startsWith('http.request:') ? key.slice(13) : group.keys.length === 1 ? group.detail : key.split(':')[2];
          const title = key.startsWith('http.request:') ? '网络访问' : group.title;
          return <div key={key} className="plugin-permission-row">
            <div><strong>{title}</strong><p>{detail}</p></div>
            <button role="switch" className={`switch${granted ? ' on' : ''}`} aria-checked={granted} aria-label={`${title} ${detail}`}
              disabled={packageBusy || !runnable || (!granted && plugins.safeMode)}
              onClick={() => void store.managePackages({kind:'setGrant', id, revision, keys:[key], allow:!granted})} />
          </div>;
        }))}
        <p>停用后保留授权。撤销权限会关闭正在运行的插件，不删除本地数据。</p>
        {!!item.grants?.length && <button className="btn" disabled={packageBusy} onClick={() => run('revokeGrants')}>撤销全部权限</button>}
      </section>}
      technical={item.signer && <><dt>签名密钥</dt><dd>{item.signer} · 已通过本机验签</dd></>}
      footer={<>
      <button className="btn" onClick={() => show('logs')}>运行日志</button>
      <span className="spacer" />
      <button className="btn" data-initial-focus onClick={close}>关闭</button>
      {update && <button className="btn primary" disabled={packageBusy} onClick={() => { close(); void store.managePackages(update.action); }}>更新至 v{update.action.version}</button>}
    </>}>
      {status.attention && <p role="alert">{incident}</p>}
      {storage && source === 'zip' && <p className="plugin-hint">未签名 ZIP 更新后使用独立数据，回滚可恢复旧版数据。</p>}
      {(storage || item.bytes > 0 || recoverable > 0) && <div className="plugin-storage">
        <span>所有版本及工作区共占用 <b>{formatBytes(item.bytes)}</b></span>
        {recoverable > 0 && <button className="btn" onClick={() => { close(); store.setPageQuery(id); store.setFilter('plugins', 'retained'); }}>查看保留数据（{recoverable}）</button>}
        {item.bytes > 0 && <button className="btn danger" data-skip-focus disabled={packageBusy} onClick={() => { close(); run('clearData'); }}>清空数据</button>}
      </div>}
    </PluginDetails>}
  </>;
}
