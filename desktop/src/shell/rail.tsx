import { Icon } from '../components/icons';
import { store, useApp } from '../lib/store';
import { sidebarNav, type NavItem } from '../lib/nav';
import { localPackageVisible } from '../plugins/registry';
import { PluginIcon } from '../plugins/plugin-icon';
import { pluginVisual } from '../plugins/identity';

export function Rail() {
  const app = useApp();
  const items = sidebarNav(app.plugins);
  const main = items.filter((n) => n.group === '主');
  const capability = items.filter((n) => n.group === '能力');
  const system = items.filter((n) => n.group === '系统');

  const button = (item: NavItem) => (
    <button
      key={item.id}
      className={`rail-btn${app.view === item.id && !app.pluginWorkspace ? ' active' : ''}`}
      data-tip={item.label + (item.kbd ? `  ${item.kbd}` : '')}
      aria-label={item.label}
      onClick={() => store.setView(item.id)}
    >
      <Icon name={item.icon} />
    </button>
  );

  return (
    <nav className="rail" aria-label="主导航" data-tip-inline="">
      {main.map(button)}
      <div className="rail-divider" />
      {capability.map(button)}
      {app.localPackages.filter(item => localPackageVisible(item, app.plugins.safeMode)).map(({ manifest, revision }) => (
        <button key={manifest.id} className={`rail-btn${app.pluginWorkspace?.item.manifest.id === manifest.id ? ' active' : ''}`} data-tip={manifest.name} aria-label={manifest.name}
          aria-busy={app.openingPackage === manifest.id} disabled={app.packageBusy && (!app.openingPackage || app.openingPackage === manifest.id)} onClick={() => void store.managePackages({ kind: 'open', id: manifest.id, revision })}>
          <PluginIcon path={pluginVisual(manifest).path} fallback="i-files" />
        </button>
      ))}
      <div className="rail-gap" />
      {system.map(button)}
    </nav>
  );
}
