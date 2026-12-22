import type { ReactNode } from 'react';
import type { PluginManifest } from '../../plugin-sdk';
import './details.css';

export function PluginTechnical({ manifest, digest, children }: {
  manifest: Pick<PluginManifest, 'id' | 'capabilities'> & Partial<Pick<PluginManifest, 'author' | 'apiVersion' | 'minAppVersion'>>;
  digest?: string;
  children?: ReactNode;
}) {
  return <details className="plugin-technical">
    <summary tabIndex={0}>技术详情</summary>
    <dl className="plugin-facts">
      <dt>插件标识</dt><dd><code>{manifest.id}</code></dd>
      {manifest.author && <><dt>作者</dt><dd>{manifest.author}</dd></>}
      {manifest.apiVersion && <><dt>运行要求</dt><dd>API v{manifest.apiVersion} · BlockCell {manifest.minAppVersion} 及以上</dd></>}
      <dt>声明权限</dt><dd>{manifest.capabilities.map(name => <code key={name}>{name}</code>)}{!manifest.capabilities.length && '无'}</dd>
      {children}
      {digest && <><dt>SHA-256</dt><dd><code>{digest}</code></dd></>}
    </dl>
  </details>;
}
