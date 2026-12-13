import { Icon } from '../components/icons';
import { store, useApp } from '../lib/store';
import { NAV } from '../lib/nav';

export function Rail() {
  const app = useApp();
  const main = NAV.filter((n) => n.group === '主');
  const capability = NAV.filter((n) => n.group === '能力');
  const system = NAV.filter((n) => n.group === '系统');

  const button = (item: (typeof NAV)[number]) => (
    <button
      key={item.id}
      className={`rail-btn${app.view === item.id ? ' active' : ''}`}
      data-tip={item.label + (item.kbd ? `  ${item.kbd}` : '')}
      aria-label={item.label}
      onClick={() => store.setView(item.id)}
    >
      <Icon name={item.icon} />
    </button>
  );

  return (
    <nav className="rail" aria-label="主导航">
      {main.map(button)}
      <div className="rail-divider" />
      {capability.map(button)}
      <div className="rail-gap" />
      {system.map(button)}
    </nav>
  );
}
