import type { IconName } from '../components/icons';
import type { ViewId } from '../lib/types';
import type { InstalledPackage } from './packages';

export function localPackageVisible(item: InstalledPackage, paused: boolean): boolean {
  return !paused && item.enabled && item.runnable && item.manifest.showInSidebar !== false;
}

export interface BuiltinPlugin {
  id: string;
  view: ViewId;
  name: string;
  icon: IconName;
  description: string;
  showInSidebar?: boolean;
}

export const builtins = [
  {
    id: 'blockcell.evolution', view: 'evolution', name: '自进化', icon: 'i-dna',
    description: '查看技能与工具的进化记录，跟踪提案进度和失败原因。',
  },
] as const satisfies readonly BuiltinPlugin[];

export type RegisteredBuiltin = typeof builtins[number];

export interface PluginState {
  disabled: string[];
  safeMode: boolean;
}

export function parsePluginState(raw: string | null): PluginState {
  if (raw === null) return { disabled: [], safeMode: false };
  try {
    const saved = JSON.parse(raw);
    if (Array.isArray(saved?.disabled) && typeof saved.safeMode === 'boolean') {
      const disabled = builtins.map(plugin => plugin.id).filter(id => saved.disabled.includes(id));
      return { disabled, safeMode: saved.safeMode };
    }
  } catch {
    return { disabled: [], safeMode: true };
  }
  return { disabled: [], safeMode: true };
}

export function pluginActive(plugin: BuiltinPlugin, state: PluginState): boolean {
  return !state.safeMode && !state.disabled.includes(plugin.id);
}

export function sidebarVisible(plugin: BuiltinPlugin, state: PluginState): boolean {
  return plugin.showInSidebar !== false && pluginActive(plugin, state);
}

export function resolveView(view: ViewId, state: PluginState): ViewId {
  const plugin = builtins.find(item => item.view === view);
  return plugin && !pluginActive(plugin, state) ? 'plugins' : view;
}
