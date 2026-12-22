import { useEffect, useRef, useState } from 'react';
import { PluginBadge } from './plugin-icon';
import { formatBytes } from '../lib/format';
import { store, useApp } from '../lib/store';
import { matchesManifest } from './catalog-model';
import { PluginDetails } from './details';
import type { MarketEntry, OnlineMarket, PackageAction } from './packages';

type Listing = { entry: MarketEntry; catalog?: undefined } | { entry: OnlineMarket['entries'][number]; catalog: OnlineMarket };

export function MarketCard(listing: Listing) {
  const { plugins, packageBusy, localPackages, openingPackage } = useApp();
  const [details, showDetails] = useState(false);
  const { manifest, status } = listing.entry;
  const { id, version, name } = manifest;
  const current = localPackages.find(item => item.manifest.id === id);
  const expired = listing.catalog && (listing.catalog.expired || Date.now() >= listing.catalog.expiresAt * 1000);
  const source = listing.catalog ? '官方签名' : '随附样例';
  const run = (action: PackageAction) => {
    showDetails(false);
    void store.managePackages(action);
  };
  const install = () => run(listing.catalog ? { kind: 'installMarket', id, version, sequence: listing.catalog.sequence }
    : { kind: 'installSample', id, version });
  const action = status === 'install' || status === 'update' ?
    <button className="btn primary" disabled={packageBusy || expired} onClick={install}>{status === 'update' ? '更新' : '安装'}</button>
    : status === 'installed' && current?.runnable && !plugins.safeMode ?
      <button className="btn primary" disabled={packageBusy} onClick={() => run({ kind: current.enabled ? 'open' : 'enable', id, revision: current.revision })}>
        {openingPackage === id ? '正在启动…' : current.enabled ? '打开' : '启用'}
      </button>
      : current && <button className="btn" onClick={() => { showDetails(false); store.setPageQuery(id); store.setFilter('plugins', 'local'); }}>管理</button>;
  const preview = !listing.catalog && <button className="btn" disabled={packageBusy || plugins.safeMode}
    title="使用模拟数据试用，将替换当前插件窗口" aria-label={`试用${name}`} onClick={() => run({ kind: 'previewSample', id, version })}>试用</button>;
  return <>
    <article className="panel plugin-entry market-entry">
      <div className="plugin-heading">
        <PluginBadge manifest={manifest} />
        <div><button className="plugin-name" title={name} onClick={() => showDetails(true)}>{name}</button>
          <p>{manifest.author} · {status === 'update' && current && `v${current.manifest.version} → `}v{version}</p></div>
      </div>
      <p className="plugin-description">{manifest.description}</p>
      {status === 'incompatible' && <p className="package-error">数据格式不兼容，需先安装过渡版本</p>}
      {status === 'conflict' && <p className="package-error">本地版本不同，不会覆盖</p>}
      <div className="plugin-footer">
        <button className="btn" aria-label={`查看${name}详情`} onClick={() => showDetails(true)}>详情</button>
        {preview}{action}
      </div>
    </article>
    {details && <PluginDetails manifest={manifest} source={source} close={() => showDetails(false)}
      changes={listing.catalog ? listing.entry.changes : undefined}
      status={status === 'installed' ? '已安装' : status === 'update' ? '可更新' : undefined}
      technical={listing.catalog && <>
        <dt>安装包大小</dt><dd>{formatBytes(listing.entry.size)}</dd>
        <dt>目录版本</dt><dd>#{listing.catalog.sequence}</dd>
        <dt>签发时间</dt><dd>{new Date(listing.catalog.issuedAt * 1000).toLocaleString()}</dd>
        <dt>有效期至</dt><dd>{new Date(listing.catalog.expiresAt * 1000).toLocaleString()}</dd>
        {listing.catalog.signer && <><dt>目录签名密钥</dt><dd>{listing.catalog.signer} · {listing.catalog.signer === listing.catalog.primaryKey ? '当前主密钥' : '轮换过渡密钥'}</dd></>}
      </>}
      footer={(preview || action) && <><span className="spacer" />{preview}{action}</>}>
      {status === 'incompatible' && <p role="alert">数据格式不兼容，需先安装过渡版本。</p>}
      {status === 'conflict' && <p role="alert">本地版本不同，不会覆盖。</p>}
      {expired && <p role="alert">市场目录已过期，请刷新后再安装或更新。</p>}
      {(status === 'install' || status === 'update' || !listing.catalog) && <p className="plugin-hint">
        {(status === 'install' || status === 'update') && '安装时可选择是否启用，插件不会自动打开。'}
        {!listing.catalog && '试用仅使用临时数据和模拟查询，不连接真实 MCP。'}
      </p>}
    </PluginDetails>}
  </>;
}

export function OnlineCatalog({ catalog }: { catalog: OnlineMarket }) {
  const { packageBusy, pageQuery } = useApp();
  const refreshed = useRef(false);
  useEffect(() => {
    if (refreshed.current || packageBusy || (catalog.error && !catalog.primaryKey)) return;
    refreshed.current = true;
    void store.managePackages({ kind: 'refreshMarket' });
  }, [packageBusy, catalog.error, catalog.primaryKey]);
  const expired = catalog.expired || Date.now() >= catalog.expiresAt * 1000;
  const entries = catalog.entries.filter(({ manifest, status, changes }) =>
    matchesManifest(pageQuery, manifest, 'official', changes, !expired && status === 'update' ? '可更新' : ''));
  if (catalog.error) return <p className="package-error" role="alert">{catalog.error}</p>;
  if (!catalog.sequence) return <p>{packageBusy ? '正在获取并验证签名目录…' : '未获取到目录，请检查网络并刷新。'}</p>;
  return <>
    <h2>官方插件 <span>{entries.length}</span></h2>
    {expired && <p className="package-error" role="alert">目录已失效，仅供浏览。请刷新后再安装。</p>}
    <div className="plugin-grid">{entries.map(entry => <MarketCard key={entry.manifest.id} entry={entry} catalog={catalog} />)}</div>
    {!entries.length && <p>{pageQuery ? '没有匹配的官方插件' : '暂无兼容的官方插件'}</p>}
  </>;
}
