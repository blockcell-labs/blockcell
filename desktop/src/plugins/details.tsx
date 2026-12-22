import type { ReactNode } from 'react';
import { createPortal } from 'react-dom';
import { Modal } from '../components/ui';
import { PluginBadge } from './plugin-icon';
import { PluginTechnical } from './technical';
import { permissionGroups, sdkPermission } from './catalog-model';
import type { PluginManifest } from '../../plugin-sdk';

export function PluginDetails({ manifest, source, status, changes, children, technical, digest, footer, close, permissions }: {
  permissions?: ReactNode;
  manifest: PluginManifest; source: string; status?: string; changes?: string; children?: ReactNode;
  technical?: ReactNode; digest?: string; footer?: ReactNode; close: () => void;
}) {
  const { capabilities, author } = manifest;
  return createPortal(<Modal title="插件详情" width={560} onClose={close} footer={footer}>
    <div className="plugin-details">
      <header>
        <PluginBadge manifest={manifest} size={50} />
        <div>
          <h2>{manifest.name}</h2>
          <div className="plugin-meta"><span>v{manifest.version}</span>
            {author && author !== 'Local' && <span>{author}</span>}<span>{source}</span>
          </div>
        </div>
        {status && <span className="plugin-detail-status">{status}</span>}
      </header>
      {manifest.description && <p>{manifest.description}</p>}
      {changes && <section><h3>版本说明</h3><p>{changes}</p></section>}
      <section>
        <h3>运行与权限</h3>
        <dl className="plugin-facts">
          {capabilities.includes('ui.workspace') && <><dt>工作区视图</dt><dd>{manifest.showInSidebar === false ? '从插件中心打开，不显示侧栏入口。' : '启用后在左侧栏显示入口。'}</dd></>}
          {capabilities.some(name => ['storage.private','fs.private','db.sqlite'].includes(name)) && <><dt>私有存储</dt><dd>按工作区隔离，每个工作区最多 5 MiB，不随 ZIP 导出。</dd></>}
          {capabilities.filter(name => name.startsWith('clipboard.') || name === 'dialog.file').map(name => <div key={name} style={{display:'contents'}}><dt>系统交互</dt><dd>{sdkPermission(name)}</dd></div>)}
          {!permissions && permissionGroups(capabilities).map(group => <div key={group.keys[0]} style={{display:'contents'}}><dt>{group.title}</dt><dd>{group.detail}</dd></div>)}
          {!capabilities.length && <><dt>声明权限</dt><dd>无</dd></>}
        </dl>
      </section>
      {permissions}
      {children}
      <PluginTechnical manifest={manifest} digest={digest}>
        {capabilities.includes('storage.private') && <><dt>数据格式</dt><dd>v{manifest.storageVersion ?? 1}</dd></>}
        {technical}
      </PluginTechnical>
    </div>
  </Modal>, document.body);
}
