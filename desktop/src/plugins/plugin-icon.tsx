import { Icon, type IconName } from '../components/icons';
import { pluginVisual, type PluginIdentity } from './identity';

export function PluginBadge({ manifest, size = 42 }: { manifest: PluginIdentity; size?: number }) {
  const { color, path } = pluginVisual(manifest);
  return <span className="plugin-icon" style={{ width: size, height: size, color, background: `color-mix(in srgb, ${color} 13%, transparent)` }}>
    <PluginIcon path={path} fallback="i-files" />
  </span>;
}

export function PluginIcon({ path, fallback }: { path?: string; fallback: IconName }) {
  if (!path) return <Icon name={fallback} />;
  return <svg className="ico" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.7"
    strokeLinecap="round" strokeLinejoin="round" aria-hidden="true"><path d={path} /></svg>;
}
