export interface PluginSelection {
  only?: string[];
  exclude?: string[];
}

export interface PluginConfig {
  plugins: {
    id: string;
    scope: 'agent' | 'process';
    requires: string[];
    state: 'selected' | 'not_compiled' | 'excluded' | 'not_included';
    path?: string;
    agents: Record<string, { state: string; path?: string }>;
  }[];
  selection: PluginSelection;
  restartRequired: boolean;
}

export function setOnlyMode(selection: PluginSelection, enabled: boolean): PluginSelection {
  const { only, ...rest } = selection;
  return enabled ? { ...rest, only: only ?? [] } : rest;
}

export function editPluginList(selection: PluginSelection, key: keyof PluginSelection, id: string, checked: boolean) {
  const ids = selection[key] ?? [];
  if (ids.includes(id) === checked) return selection;
  return { ...selection, [key]: checked ? [...ids, id] : ids.filter(item => item !== id) };
}

function rootSelection({ only, exclude }: PluginSelection): PluginSelection {
  return {
    ...(only !== undefined && { only }),
    ...(exclude !== undefined && { exclude }),
  };
}

export function pluginUpdate(previous: PluginSelection, selection: PluginSelection) {
  return { previous: rootSelection(previous), selection: rootSelection(selection) };
}
