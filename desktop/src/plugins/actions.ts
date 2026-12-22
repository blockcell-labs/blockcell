import type { InstalledPackage } from './packages';
import type { OpenPlugin } from './open-queue';
import { pluginVisual } from './identity.ts';

export function pluginActions(items: InstalledPackage[], paused: boolean) {
  if (paused) return [];
  return items.filter(item => item.enabled && item.runnable).flatMap(({ manifest, revision }) => {
    const action: OpenPlugin = { kind: 'open', id: manifest.id, revision };
    const base = { id: `plugin:${manifest.id}`, iconPath: pluginVisual(manifest).path, hint: manifest.id };
    return [{ ...base, label: `打开${manifest.name}`, action }, ...(manifest.commands ?? []).map(command => ({
      ...base, id: `${base.id}:${command.id}`, label: `${manifest.name} · ${command.title}`,
      action: { ...action, command: command.id },
    }))];
  });
}
