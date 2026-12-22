import { Icon } from '../components/icons';
import { store, useApp } from '../lib/store';
import { availableUpdates, pluginSection, sectionTitles } from './catalog-model';
import { builtins } from './registry';

export function PluginSidebar() {
  const { localPackages, pluginMarket, onlineMarket, filters, pageQuery } = useApp();
  const section = pluginSection(filters.plugins);
  const updates = availableUpdates(localPackages, pluginMarket, onlineMarket);
  const links = [
    { id: 'market', icon: 'i-globe', count: null },
    { id: 'all', icon: 'i-dash', count: builtins.length + localPackages.length },
    { id: 'updates', icon: 'i-refresh', count: updates.size },
  ] as const;
  const search = section === 'retained' ? '搜索保留数据' : '搜索插件';
  return <aside className="plugin-sidebar" aria-label="插件中心">
    <header><strong>插件中心</strong></header>
    <label className="plugin-search"><Icon name="i-search" />
      <input type="search" aria-label={search} placeholder={search} value={pageQuery}
        onChange={event => store.setPageQuery(event.target.value)} />
    </label>
    <nav aria-label="插件分类">{links.map(({ id, icon, count }) =>
      <button key={id} aria-current={section === id ? 'page' : undefined} onClick={() => {
        store.setPageQuery('');
        store.setFilter('plugins', id);
      }}>
        <Icon name={icon} />{sectionTitles[id]}{count !== null && <span>{count}</span>}
      </button>)}
    </nav>
  </aside>;
}
