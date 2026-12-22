import catalog from '../../plugin-sdk/icons.json' with { type: 'json' };
import type { PluginManifest } from '../../plugin-sdk';

export type PluginIdentity = Pick<PluginManifest, 'id' | 'name' | 'icon' | 'iconColor' | 'iconPath'>;

export function pluginVisual({ id, name, icon, iconColor, iconPath }: PluginIdentity) {
  const label = name.toLowerCase();
  const match = icon && Object.hasOwn(catalog.icons, icon) ? catalog.icons[icon]
    : catalog.priority.map(key => catalog.icons[key as keyof typeof catalog.icons]).find(entry => entry.keywords.some(word => label.includes(word)));
  const colors = catalog.palette.map(key => catalog.colors[key as keyof typeof catalog.colors]);
  const hash = Array.from(id).reduce((sum, letter) => (sum * 31 + letter.charCodeAt(0)) >>> 0, 0);
  const color = iconColor && Object.hasOwn(catalog.colors, iconColor) ? catalog.colors[iconColor]
    : match ? catalog.colors[match.color as keyof typeof catalog.colors] : colors[hash % colors.length];
  return { path: iconPath || (match ?? catalog.icons.puzzle).path, color };
}
