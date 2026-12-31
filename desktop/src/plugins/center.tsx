import { useEffect, useState } from 'react';
import { Icon } from '../components/icons';
import { Dropdown } from '../components/Dropdown';
import { ActionMenu, PageActions, RefreshAction } from '../components/page-actions';
import { ContextTarget } from '../components/context-menu';
import { store, useApp } from '../lib/store';
import { formatBytes } from '../lib/format';
import { supportsPackages } from './packages';
import { droppedZip } from './drop';
import { OnlineCatalog, MarketCard } from './online-catalog';
import { InstalledCard } from './installed-card';
import { availableUpdates, matchesInstalled, matchesManifest, matchesTerms, packageStatus, pluginSection, sourceLabels } from './catalog-model';
import { builtins, pluginActive } from './registry';
import './center.css';

function RetainedStorage() {
  const { retainedData, legacyBytes, pageQuery, packageBusy } = useApp();
  const records = retainedData.filter(item => matchesTerms(pageQuery, item.name, item.id, sourceLabels[item.source], item.digest ?? '', `v${item.storageVersion ?? 1}`));
  const legacy = legacyBytes > 0 && store.matchesPageQuery('旧版残留数据');
  const total = retainedData.reduce((sum, item) => sum + item.bytes, legacyBytes);
  return <>
    <h2>保留数据 <span>共 {formatBytes(total)}</span></h2>
    <p>卸载时保留的私有数据不会自动交给新安装的插件。恢复涵盖所有工作区，不会覆盖目标分区已有的数据。</p>
    {records.map(({ token, name, id, revision, bytes, saved, source, digest, occupied, storageVersion = 1 }) => <article className="panel plugin-entry local-package" key={token}>
      <div className="plugin-heading"><div><b>{name}</b><p>{id} · {sourceLabels[source]}</p></div><b>{formatBytes(bytes)}</b></div>
      <p>{new Date(saved * 1000).toLocaleString()} 保留 · 数据格式 v{storageVersion}{digest && <> · ZIP 摘要 <code title={digest}>{digest.slice(0, 12)}…</code></>}</p>
      <div className="plugin-footer">
        {revision && occupied ? <span>当前版本已有数据，无法覆盖。可先卸载并保留现有数据，再重新安装。</span>
          : revision ? <button className="btn primary" disabled={packageBusy} onClick={() => void store.managePackages({ kind: 'restoreData', id, revision, token })}>恢复到已安装插件</button>
          : <span>{source === 'unknown' ? '来源无法确认，仅可删除' : source === 'zip' ? '请重新安装内容完全相同的 ZIP' : source === 'project' ? `请从原项目安装支持数据格式 v${storageVersion} 的版本` : `请安装同来源且支持数据格式 v${storageVersion} 的版本`}</span>}
        <button className="btn" disabled={packageBusy} onClick={() => void store.managePackages({ kind: 'discardData', token })}>删除保留数据</button>
      </div>
    </article>)}
    {legacy && <article className="panel plugin-entry local-package">
      <b>旧版残留数据 · {formatBytes(legacyBytes)}</b>
      <p>旧版本卸载时未保留来源信息，无法安全恢复。清理不会影响已安装插件或其他保留记录。</p>
      <div className="plugin-footer"><button className="btn" disabled={packageBusy} onClick={() => void store.managePackages({ kind: 'cleanLegacy' })}>清理旧版残留</button></div>
    </article>}
    {!records.length && !legacy && !packageBusy && <div className="p-empty">{pageQuery ? '没有匹配的数据' : '暂无保留数据'}</div>}
  </>;
}

export default function PluginCenter() {
  const { plugins, filters, pageQuery, packageBusy, openingPackage, packageError, localPackages, pluginMarket, onlineMarket, marketActivity } = useApp();
  const native = supportsPackages();
  const [dragging, setDragging] = useState(false);
  useEffect(() => {
    if (!native) return;
    const accepts = (event: DragEvent) => event.target instanceof Element &&
      !!event.target.closest('.plugins-mode .pane-body') && !document.querySelector('[aria-modal="true"]') && !store.getSnapshot().packageBusy;
    const over = (event: DragEvent) => {
      if (!event.dataTransfer?.types.includes('Files')) return;
      event.preventDefault();
      const allowed = accepts(event);
      event.dataTransfer.dropEffect = allowed ? 'copy' : 'none';
      setDragging(allowed);
    };
    const reset = () => setDragging(false);
    const leave = (event: DragEvent) => { if (!event.relatedTarget) reset(); };
    const drop = (event: DragEvent) => {
      reset();
      if (!event.dataTransfer?.types.includes('Files')) return;
      event.preventDefault();
      if (!accepts(event)) return;
      try {
        const file = droppedZip(event.dataTransfer.files);
        void store.managePackages({ kind: 'importZip', file });
      } catch (error) {
        store.toast(error instanceof Error ? error.message : '无法读取插件 ZIP');
      }
    };
    window.addEventListener('dragover', over);
    window.addEventListener('dragleave', leave);
    window.addEventListener('drop', drop);
    window.addEventListener('dragend', reset);
    return () => {
      window.removeEventListener('dragover', over);
      window.removeEventListener('dragleave', leave);
      window.removeEventListener('drop', drop);
      window.removeEventListener('dragend', reset);
    };
  }, [native]);
  const section = pluginSection(filters.plugins);
  const market = section === 'market';
  useEffect(() => {
    document.querySelector('.plugins-mode .pane-body')?.scrollTo(0, 0);
  }, [filters.plugins, pageQuery]);
  useEffect(() => {
    if (!onlineMarket?.sequence || onlineMarket.expired) return;
    let timer: number;
    const expire = () => {
      const remaining = onlineMarket.expiresAt * 1000 - Date.now();
      if (remaining <= 0) store.expirePluginCatalog(onlineMarket);
      else timer = window.setTimeout(expire, Math.min(remaining, 2_147_483_647));
    };
    expire();
    return () => window.clearTimeout(timer);
  }, [onlineMarket]);
  const updates = availableUpdates(localPackages, pluginMarket, onlineMarket);
  const attention = localPackages.filter(item => packageStatus(item, plugins.safeMode).attention).length;
  const entries = pluginMarket.filter(({ manifest, status }) => matchesManifest(pageQuery, manifest, 'bundled', status === 'update' ? '可更新' : ''));
  const packages = localPackages.filter(item => {
    const update = updates.get(item.manifest.id);
    const status = packageStatus(item, plugins.safeMode);
    return matchesInstalled(item, filters.plugins, plugins.safeMode, !!update) &&
      matchesManifest(pageQuery, item.manifest, item.source, status.label, status.attention ? '待处理 异常' : '', update ? `可更新 v${update.action.version}` : '');
  });
  const priority = (item: typeof localPackages[number]) => packageStatus(item, plugins.safeMode).attention ? 0 : updates.has(item.manifest.id) ? 1 : 2;
  packages.sort((left, right) => priority(left) - priority(right));
  const visible = builtins.filter(plugin => {
    if (!['all', 'builtin', 'enabled', 'disabled'].includes(filters.plugins ?? 'all')) return false;
    if (filters.plugins === 'enabled' && !pluginActive(plugin, plugins)) return false;
    if (filters.plugins === 'disabled' && !plugins.disabled.includes(plugin.id)) return false;
    return matchesTerms(pageQuery, plugin.name, plugin.id, plugin.description, '内置', plugins.disabled.includes(plugin.id) ? '已停用' : plugins.safeMode ? '已暂停' : '已启用');
  });
  const retained = native && filters.plugins === 'retained';
  const select = (filter: string) => {
    store.setPageQuery('');
    store.setFilter('plugins', filter);
  };
  const refresh = () => void store.managePackages(onlineMarket && (market || filters.plugins === 'updates')
    ? { kind: 'refreshMarket' } : { kind: 'sync', paused: plugins.safeMode });
  const filterItems = [
    { value: 'all', label: '全部插件' },
    { value: 'enabled', label: '已启用' }, { value: 'disabled', label: '已停用' },
    ...(native ? [
      { value: 'attention', label: '待处理', badge: attention || undefined },
      { value: 'builtin', label: '内置插件', group: '来源' },
      { value: 'official', label: '官方插件' }, { value: 'bundled', label: '随附样例' },
      { value: 'personal', label: '本地导入与创作' },
      { value: 'local', label: '全部非内置插件' },
    ] : []),
  ];
  return <section className="view plugin-center">
    {dragging && <div className="plugin-drop" role="status"><Icon name="i-import" /><b>松开以检查插件 ZIP</b><span>一次一个文件，不超过 10 MiB。确认后才会安装。</span></div>}
    <PageActions>
      {section === 'all' && <Dropdown variant="standard" label="筛选插件" items={filterItems} value={filters.plugins ?? 'all'} choose={value => store.setFilter('plugins', value)} />}
      {native && <RefreshAction loading={packageBusy} refresh={refresh} label={market && onlineMarket ? '刷新在线目录' : '刷新插件'} />}
      {native && <button className="btn" title="选择文件，或直接将 ZIP 拖入插件中心" disabled={packageBusy} onClick={() => void store.managePackages({ kind: 'import' })}>导入 ZIP</button>}
      <ActionMenu label="插件中心更多操作">
        {onlineMarket && <button role="menuitem" disabled={packageBusy} onClick={() => void store.managePackages({ kind: 'refreshMarket' })}>检查更新</button>}
        {native && <button role="menuitem" onClick={() => select('retained')}>插件数据管理</button>}
        <button role="menuitem" disabled={packageBusy && !openingPackage} onClick={() => store.setPluginSafeMode(!plugins.safeMode)}>
          {plugins.safeMode ? '退出安全模式' : '进入安全模式'}
        </button>
      </ActionMenu>
    </PageActions>
    {plugins.safeMode && <div className="plugin-safety paused"><Icon name="i-shield" />
      <div><b>安全模式已开启</b><p>所有插件已暂停，退出后恢复原有启停状态。</p></div>
      <button className="btn" disabled={packageBusy && !openingPackage} onClick={() => store.setPluginSafeMode(false)}>退出安全模式</button>
    </div>}
    {packageBusy && <p role="status">{marketActivity || (openingPackage ? '正在启动插件，等待页面就绪…' : '正在处理插件包…')}</p>}
    {packageError && <p className="package-error" role="alert">{packageError}</p>}
    {retained ? <RetainedStorage /> : market ? <>
      {onlineMarket && <OnlineCatalog catalog={onlineMarket} />}
      {entries.length > 0 && <>
        <h2>随附样例 <span>{entries.length}</span></h2>
        <div className="plugin-grid">{entries.map(entry => <MarketCard key={entry.manifest.id} entry={entry} />)}</div>
      </>}
      {!onlineMarket && !entries.length && !packageBusy && <div className="p-empty">
        {pageQuery ? '没有匹配的插件' : <>插件市场暂未开放<br />{native ? '点击右上角「导入 ZIP」，或将插件 ZIP 拖入此页面，确认后即可安装。' : '请使用桌面客户端导入插件 ZIP。'}</>}
      </div>}
    </> : <>
    <div className="plugin-grid">
      {packages.map(item => <InstalledCard key={item.revision} item={item} update={updates.get(item.manifest.id)} />)}
      {visible.map(plugin => {
      const enabled = !plugins.disabled.includes(plugin.id);
      const active = pluginActive(plugin, plugins);
      const toggle = () => store.setPluginEnabled(plugin.id, !enabled);
      return <ContextTarget key={plugin.id} label="内置插件操作" items={[
        ['打开', () => store.setView(plugin.view), !active],
        [enabled ? '停用' : '启用', toggle, plugins.safeMode],
      ]}><article className="panel plugin-entry">
        <div className="plugin-heading">
          <span className="plugin-icon"><Icon name={plugin.icon} /></span>
          <div><b>{plugin.name}</b><p>内置插件 · 随应用更新</p></div>
          <button role="switch" className={`switch${enabled ? ' on' : ''}`} aria-checked={enabled} title="仅影响桌面管理页面，不会更改后台进化策略或停止任务"
            aria-label={`启用${plugin.name}`} disabled={plugins.safeMode}
            onClick={toggle} />
        </div>
        <p className="plugin-description">{plugin.description}</p>
        <div className="plugin-footer">
          <span className={active ? 'available' : ''}>{!enabled ? '已停用' : active ? '已启用' : '安全模式已暂停'}</span>
          {active && <button className="btn primary" onClick={() => store.setView(plugin.view)}>打开</button>}
        </div>
      </article></ContextTarget>;
    })}</div>
    {!visible.length && !packages.length && !packageBusy && <div className="p-empty">{pageQuery ? '没有匹配的插件' : filters.plugins === 'attention' ? '暂无需要处理的插件' : filters.plugins === 'updates' ? '当前目录暂无可用更新' : '此分组暂无插件'}
      <button className="btn" onClick={() => select('all')}>查看全部</button>
    </div>}

    </>}
  </section>;
}
