import { useEffect, useSyncExternalStore } from 'react';
import { store } from '../../lib/store';
import { invokeWithDialog } from '../../lib/desktop-dialog';
import type { InstalledPackage } from '../../plugins/packages';
import { pluginBatch, sessionPlugin, upgradePrompt } from '../../plugins/project';
import { runtimeRepair } from '../../plugins/diagnostics';
import { Project, type ProjectInfo } from './model';

export interface RecentProject { id: string; name: string; alias?: string; pinned?: boolean }
export type RecentAction = 'pin' | 'unpin' | 'rename' | 'remove' | 'location' | 'reveal' | 'touch';

const listeners = new Set<() => void>();
let snapshot: { items: RecentProject[]; error?: string } = { items: [] };
let request = 0;
let opening = false;

function subscribe(listener: () => void) {
  listeners.add(listener);
  return () => { listeners.delete(listener); };
}

export async function refreshProjects() {
  const token = ++request;
  try {
    const { invoke } = await import('@tauri-apps/api/core');
    const items = await invoke<RecentProject[]>('recent_projects');
    if (token !== request) return;
    snapshot = { items };
  } catch (reason) {
    if (token !== request) return;
    snapshot = { items: snapshot.items, error: String(reason) };
  }
  listeners.forEach(listener => listener());
}

export function useRecentProjects(enabled: boolean) {
  const data = useSyncExternalStore(subscribe, () => snapshot);
  useEffect(() => { if (enabled) void refreshProjects(); }, [enabled]);
  return data;
}

export async function recentAction(id: string, action: RecentAction, value?: string) {
  const { invoke } = await import('@tauri-apps/api/core');
  const result = await invoke<string | null>('recent_project_action', { id, action, value });
  if (action !== 'location' && action !== 'reveal') await refreshProjects();
  return result;
}

type Destination = { navigate: true; session?: string; plugin?: InstalledPackage } | { navigate: false; previous?: Project; tab: 'project' | 'out' };

async function open(recentId: string | undefined, destination: Destination, resuming?: () => boolean, forPlugin = false) {
  if (opening) return false;
  const origin = store.output;
  const previous = origin.project;
  const { agentId, activeId } = store.getSnapshot();
  if (!destination.navigate && previous !== destination.previous) {
    store.setInspTab('project');
    return false;
  }
  opening = true;
  let created: Project | undefined;
  try {
    const target = destination.navigate ? destination.session : activeId;
    let project = recentId ? store.openWorkspace(recentId, target) : undefined;
    if (!project) {
      const info = await invokeWithDialog<ProjectInfo | null>('choose_project', { recentId, resume: !!resuming });
      if (!info) return false;
      created = new Project(info);
      if (resuming && !resuming()) return false;
      const loaded = info.recentId && store.openWorkspace(info.recentId, target);
      project = loaded && loaded.info.trusted === info.trusted ? loaded : created;
      void refreshProjects();
    }
    if (forPlugin && (!project.info.trusted || project.info.recentId !== recentId || project.running || project.busy || project.dirty || project.snippets.length)) {
      store.toast('原插件项目未获信任或有待处理的操作，请在最近项目中检查');
      return false;
    }
    const location = (await project.call<string>('location')).replaceAll('\\', '/').replace(/\/+$/, '');
    if (!location || (project.root && location !== project.root)) throw Error('项目目录已变化，请重新选择');
    project.root = location;
    const current = store.getSnapshot();
    if (resuming && !resuming()) return false;
    const plugin = destination.navigate && destination.plugin;
    if (origin !== store.output || previous !== origin.project || current.view !== (plugin ? 'plugins' : 'chat') || current.agentId !== agentId || current.activeId !== activeId) return false;
    if (destination.navigate) {
      if (plugin && (project.info.recentId !== recentId || store.pluginSession(plugin) !== destination.session ||
          !current.localPackages.some(item => item.revision === plugin.revision && item.digest === plugin.digest))) {
        store.toast('插件或原项目会话已变化，请刷新后重试');
        return false;
      }
      const key = JSON.stringify([agentId, destination.session]);
      const prepare = plugin && project.info.trusted && !store.drafts.has(key);
      if (prepare) {
        const draft = plugin.manifest.id.slice('local.generated.'.length);
        const batch = plugin.origin ? pluginBatch(sessionPlugin(agentId, plugin.origin.chat, plugin.origin.recent)) : [];
        const value = upgradePrompt(draft, plugin.manifest.version, true, batch.some(entry => entry.draft === draft)) + runtimeRepair(plugin);
        store.drafts.set(key, { value, chips: [], planOnly: false });
      }
      if (!store.enterProject(project, destination.session)) {
        if (prepare) store.drafts.delete(key);
        return false;
      }
    } else {
      if (previous?.dirty || previous?.busy || previous?.running || previous?.consoleRunning || previous?.snippets.length) return false;
      store.attachProject(project, destination.tab);
    }
    const fresh = created === project;
    if (fresh) created = undefined;
    else if (recentId) void recentAction(recentId, 'touch').catch(() => refreshProjects());
    if (project.info.temporaryTrust && fresh) store.toast('未能保存目录信任，本次仍可编辑，下次打开将重新询问');
    void project.refresh();
    void project.review.load();
    if (fresh) void project.restoreLayout().then(missing => {
      if (missing && store.output.project === project) store.toast(`跳过 ${missing} 个不可读取的文件`);
    });
    return true;
  } catch (reason) {
    if (resuming && !resuming()) return false;
    store.toast(recentId ? `无法返回项目，请重新选择目录或移除记录：${String(reason)}` : String(reason));
    return false;
  } finally {
    created?.close();
    opening = false;
  }
}

export function resumeProject(recentId: string, current: () => boolean, forPlugin = false) {
  return open(recentId, { navigate: false, tab: 'project' }, current, forPlugin);
}

export function navigateProject(recentId?: string, session?: string) {
  return open(recentId, { navigate: true, session });
}

export function returnToPluginProject(plugin: InstalledPackage) {
  const session = store.pluginSession(plugin);
  if (!session || !plugin.origin) return store.toast('找不到原项目会话，请在最近项目中检查目录和会话是否仍然存在');
  void open(plugin.origin.recent, { navigate: true, session, plugin });
}

export function choose(recentId?: string, previous?: Project, tab: 'project' | 'out' = 'project') {
  return open(recentId, { navigate: false, previous, tab });
}
