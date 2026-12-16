import { useEffect, useState } from 'react';
import { store } from '../../../lib/store';
import { API } from '../../../lib/api';
import { gitGroups, isConflict, type Change, type Project } from '../model';
import { fetchDue, safePatch, stageWarning, syncKey, syncState } from './policy';

export type Compare = (action: string, path: string, title: string, base?: string) => void;
export interface Commit { id: string; date: string; title: string; author: string }
interface Remote { name: string; branch: string; tip: string; url: string | null; ahead: number | null; behind: number | null }
interface Overview {
  branch: string; head: string; upstream?: string; branches: string[]; remotes: Remote[]; remoteBranches: string[];
  stashes: { id: string; title: string; date: string }[];
}
interface Index { branch: string; head: string; tree: string; paths: string[] }
type Stats = Record<string, Record<string, [number, number]>>;
const labels = {
  create_branch: '创建分支', switch_branch: '切换分支', delete_branch: '删除分支', rename_branch: '重命名分支',
  track_branch: '创建跟踪分支', add_remote: '添加远端', remove_remote: '移除远端', fetch: '获取', pull: '快进拉取', push: '推送',
  stash: '储藏修改', apply_stash: '恢复储藏', drop_stash: '删除储藏', publish: '发布分支',
};
type Operation = keyof typeof labels;
export type Git = ReturnType<typeof useGit>;

const snapshots = new WeakMap<object, Promise<Overview>>();
function overview(project: Project, status: object) {
  let pending = snapshots.get(status);
  if (!pending) {
    pending = project.call<Overview>('git_overview');
    snapshots.set(status, pending);
  }
  return pending;
}

export function useGit(project: Project, visible: boolean) {
  const [data, show] = useState<Overview>();
  const [stats, updateStats] = useState<Stats>({});
  const [error, fail] = useState('');
  const status = project.status;
  const [loaded, markLoaded] = useState<typeof status>();
  useEffect(() => {
    if (!visible || !project.info.trusted) return;
    const refresh = () => {
      if (!document.hidden && !project.busy && !project.running && !project.gitFetching) void project.refresh();
    };
    refresh();
    const timer = setInterval(refresh, 30000);
    document.addEventListener('visibilitychange', refresh);
    return () => { clearInterval(timer); document.removeEventListener('visibilitychange', refresh); };
  }, [project, visible]);
  useEffect(() => {
    if (!status || !project.info.trusted) return;
    let active = true;
    overview(project, status).then(result => {
      if (active) { show(result); markLoaded(status); fail(''); }
    }).catch(reason => { if (active) { show(undefined); fail(String(reason)); } });
    if (!status.files.length) updateStats({});
    if (status.files.length) project.call<Stats>('git_stats').then(result => {
      if (active) updateStats(result);
    }).catch(() => { if (active) updateStats({}); });
    return () => { active = false; };
  }, [project, status]);
  const files = status?.files ?? [];
  const groups = gitGroups(files);
  const conflicts = files.filter(file => isConflict(file.code));
  const branch = data?.branch ?? '';
  const source = [project.gitRemote, data?.upstream, 'origin'].map(name => data?.remotes.find(item => item.name === name)).find(Boolean) ?? data?.remotes[0];
  const destination = source?.branch || branch;
  const target = source ? `${source.name}/${destination}` : '';
  const key = syncKey(source?.name ?? '', destination, source?.url ?? '');
  const missing = project.gitMissing.has(key);
  const remote = source && missing ? { ...source, tip: '', ahead: null, behind: null } : source;
  const sync = syncState(remote?.ahead ?? null, remote?.behind ?? null);
  const publish = !!remote?.url && !remote.tip && !sync.known;
  const message = project.commitDrafts.get(branch) ?? '';
  const ready = !!data?.head && !!branch;
  const busy = project.busy || project.running || !!project.gitFetching || (!!data && loaded !== status);
  const blocked = busy || !ready;
  const clean = !files.length && !project.dirty;
  const canCommitPush = ready && !!remote?.url && !remote.behind && !conflicts.length && !project.gitFetching && (sync.known || publish);
  const canPush = canCommitPush && (sync.canPush || publish);
  const retry = project.gitRetry;
  const canRetry = retry?.key === key && retry.branch === branch && retry.head === data?.head && canPush;
  const current = () => store.output.project === project;
  function view(next: Project['gitView']) { project.gitView = next; project.update(); }
  function setMessage(text: string) { project.commitDrafts.set(branch, text); project.update(); }
  function chooseRemote(name: string) { project.gitRemote = name; project.persistFiles(); }
  async function perform(label: string, work: () => Promise<boolean>, refresh = true) {
    if (!current() || project.busy || project.running) return false;
    project.busy = true; project.gitPending = label; project.gitNotice = ''; project.update();
    try { return await work(); }
    catch (reason) { project.gitNotice = String(reason); return false; }
    finally {
      try {
        if (refresh) {
          await project.synchronize();
          if (project.status) await overview(project, project.status).catch(() => undefined);
        }
      }
      finally { project.busy = false; project.gitPending = ''; project.update(); }
    }
  }
  async function operation(action: Operation, name: string, url: string, head = data?.head) {
    const fetching = action === 'fetch' || action === 'pull';
    if (fetching) project.gitAttempt.set(key, Date.now());
    let result: boolean | { missing?: boolean; pulled?: number; warning?: string };
    try {
      result = await project.call('git_operation', action, { text: JSON.stringify({ branch, head, name, url, target: destination }) });
    } catch (reason) {
      if (fetching) project.gitFailed.set(key, String(reason));
      throw reason;
    }
    if (result && (fetching || action === 'push' || action === 'publish')) {
      project.gitFailed.delete(key);
      project.gitFetched.set(key, Date.now());
      project.gitAttempt.set(key, Date.now());
      if (typeof result === 'object' && result.missing) { project.gitMissing.add(key); return false; }
      if (typeof result === 'object' && result.warning) project.gitNotice = result.warning;
      project.gitMissing.delete(key);
      if (!fetching) project.gitRetry = undefined;
    }
    return result;
  }
  useEffect(() => {
    if (!visible || !ready || !remote?.url || loaded !== status || project.info.temporaryTrust || project.gitView !== 'changes') return;
    const check = async () => {
      if (document.hidden || !current() || project.busy || project.running || project.gitFetching || !fetchDue(project.gitAttempt.get(key), Date.now())) return;
      project.gitFetching = key; project.update();
      try {
        await operation('fetch', remote.name, remote.url!);
        if (current()) await project.refresh();
      } catch { return; }
      finally { project.gitFetching = ''; project.update(); }
    };
    const initial = setTimeout(check, 1500);
    const timer = setInterval(check, 30000);
    return () => { clearTimeout(initial); clearInterval(timer); };
  }, [project, key, branch, data, status, loaded, visible, ready, project.gitView]);
  function run(action: Operation, name = '', url = '') {
    let pulled: number | undefined;
    return perform(labels[action], async () => {
      if (!ready) throw Error('需要已提交的本地分支');
      if (project.dirty && ['switch_branch','pull','stash','apply_stash'].includes(action)) throw Error('请先保存编辑器草稿');
      if (['fetch','pull','push','publish'].includes(action)) {
        if (!remote?.url) throw Error('请先配置可用的 HTTPS 远端');
        name = remote.name; url = remote.url;
      }
      const result = await operation(action, name, url);
      if (!result) return false;
      if (typeof result === 'object') pulled = result.pulled;
      if (action === 'add_remote') chooseRemote(name);
      if (action === 'remove_remote') { chooseRemote(''); project.gitFetched.delete(key); project.gitAttempt.delete(key); project.gitFailed.delete(key); project.gitMissing.delete(key); }
      return true;
    }).then(async done => {
      if (!done || !current()) return false;
      const latest = project.status && await overview(project, project.status).catch(() => undefined);
      const updated = latest?.remotes.find(item => item.name === remote?.name);
      const message = action === 'fetch' ? updated?.behind ? `已获取，远端有 ${updated.behind} 个新提交` : `已获取 ${target}`
        : action === 'pull' ? pulled === 0 ? '当前分支已是最新' : `已拉取 ${pulled ?? remote?.behind} 个提交`
        : action === 'push' ? `已推送 ${remote?.ahead} 个提交至 ${target}` : action === 'publish' ? `已发布至 ${target}` : `${labels[action]}完成`;
      store.toast(message);
      return true;
    });
  }
  function discard(entries: Change[]) {
    return perform('放弃修改', async () => {
      if (project.dirty) throw Error('请先保存编辑器草稿');
      const done = await project.call<boolean>('discard_worktree', '', { text: JSON.stringify(entries) });
      if (done && current()) store.toast(`已放弃 ${entries.length} 个文件的未暂存修改`);
      return done;
    });
  }
  function stage(entries: Change[], add: boolean) {
    const label = add ? '暂存' : '取消暂存';
    return perform(label, async () => {
      if (!entries.length) return false;
      const dirty = project.tabs.find(tab => (tab.saving || tab.text !== tab.base) && entries.some(file => file.path === tab.path));
      if (dirty) throw Error(`请先保存 ${dirty.path}`);
      const warning = stageWarning(entries, add);
      if (warning) {
        const body = (add ? '将按磁盘上的完整文件暂存。' : '将取消整个文件的暂存，保留工作区内容。') + '\n' + entries.filter(file => stageWarning([file], add)).map(file => file.path).join('\n');
        if (!await store.confirmDialog({ title: `${warning}，继续${label}？`, body, confirmLabel: `${label} ${entries.length} 个文件`, danger: false })) return false;
      }
      if (!current() || project.running) return false;
      await project.call(add ? 'stage_batch' : 'unstage_batch', '', { text: JSON.stringify(entries) });
      if (current()) store.toast(`已${label} ${entries.length} 个文件`);
      return true;
    });
  }
  function commit(push: boolean, amend = false, stageAll = false) {
    let summary = '';
    return perform(amend ? '修订' : push ? '提交并推送' : '提交', async () => {
      if (!message.trim() || !branch || conflicts.length || (push && !canCommitPush)) return false;
      const entries = stageAll ? files : groups[0].files;
      if (stageAll) {
        if (project.dirty || groups[0].files.length || !files.length) throw Error('请保存草稿并核对暂存区');
        const warning = stageWarning(files);
        if (warning && !await store.confirmDialog({ title: `${warning}，仍然全部暂存？`, body: files.map(file => file.path).join('\n'), confirmLabel: '全部暂存', danger: false })) return false;
        if (!current() || project.running || project.dirty) return false;
        await project.call('stage_batch', '', { text: JSON.stringify(files) });
      }
      const receipt = await project.call<false | { head: string; verified: boolean }>(amend ? 'amend' : 'commit', '', {
        text: message, base: JSON.stringify({ branch, head: data?.head, paths: entries.map(file => file.path) }),
      });
      if (!receipt) return false;
      setMessage('');
      summary = `本地已提交 ${receipt.head.slice(0, 7)}`;
      if (push) {
        project.gitPending = '提交后推送'; project.update();
        try {
          if (!current() || !receipt.verified || !remote?.url) throw Error('无法核对提交或远端，请检查后再推送');
          project.gitRetry = { key, branch, head: receipt.head };
          if (!await operation(publish ? 'publish' : 'push', remote.name, remote.url, receipt.head)) {
            project.gitNotice = `${summary}，已取消推送。可直接点击 Push 推送至 ${target}，无需再次提交。`;
            return false;
          }
        } catch (reason) { throw Error(`${summary}。${String(reason)}。请勿重复提交。`); }
      }
      return true;
    }).then(async done => {
      if (!done || !current()) return false;
      const latest = project.status && await overview(project, project.status).catch(() => undefined);
      const ahead = latest?.remotes.find(item => item.name === remote?.name)?.ahead;
      store.toast(push ? `${summary}，已推送至 ${target}` : ahead ? `${summary}，${ahead} 个提交待推送` : summary);
      return true;
    });
  }
  function generate() {
    return perform('生成说明', async () => {
      const agent = store.getSnapshot().agentId, route = store.chatModel;
      const index = await project.call<Index>('git_index');
      if (index.branch !== branch || index.head !== data?.head || index.paths.length > 20) throw Error('请刷新仓库，并将暂存范围控制在 20 个文件以内');
      let patch = '';
      for (const path of index.paths) {
        patch += safePatch(path, await project.call<string>('staged', path)) + '\n';
        if (patch.length > 12000) throw Error('暂存差异超过 12000 字，请缩小范围');
      }
      const check = async () => {
        const latest = await project.call<Index>('git_index');
        if (!current() || latest.branch !== branch || latest.head !== index.head || latest.tree !== index.tree || store.getSnapshot().agentId !== agent || store.chatModel !== route || (project.commitDrafts.get(branch) ?? '') !== message) throw Error('项目、模型、暂存内容或草稿已变化，请重试');
      };
      await check();
      if (!await store.confirmDialog({ title: '生成提交说明？', body: `将以下暂存差异发送给${route?.model ?? '当前智能体默认模型'}，请确认不含敏感信息。${message ? '将替换当前草稿。' : ''}\n${index.paths.join('\n')}`, confirmLabel: '生成说明', danger: false })) return false;
      await check();
      const result = await API.gitMessage(agent, patch, route);
      if (!result.message) throw Error(result.error || '未生成说明');
      await check(); setMessage(result.message);
      return true;
    }, false);
  }
  return { project, data, stats, error, remote, target, key, missing, publish, branch, sync, ready, blocked, busy, clean, canPush, canCommitPush, canRetry, files, groups, conflicts, message, view, setMessage, chooseRemote, run, stage, discard, commit, generate };
}
