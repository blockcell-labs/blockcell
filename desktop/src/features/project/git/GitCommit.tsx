import { useState } from 'react';
import { Icon } from '../../../components/icons';
import { store } from '../../../lib/store';
import { Popup, type Point } from '../Workbench';
import type { Commit, Git } from './controller';

export function GitCommit({ git }: { git: Git }) {
  const [recent, show] = useState<{ point: Point; messages: string[] }>();
  const { project, message, setMessage, branch, conflicts, busy } = git;
  const count = git.groups[0].files.length;
  const canWrite = !!count && !busy && !!branch && !conflicts.length;
  const enabled = canWrite && !!message.trim();
  const stageAll = !count && !!git.files.length && !conflicts.length;
  const pending = project.gitPending;
  async function history(point: Point) {
    try {
      const entries = await project.call<Commit[]>('git_history');
      if (!entries.length) return store.toast('暂无提交记录');
      show({ point, messages: [...new Set(entries.map(entry => entry.title))].slice(0, 10) });
    } catch (reason) { store.toast(String(reason)); }
  }
  async function reuse(text: string) {
    if (message && !await store.confirmDialog({ title: '替换当前提交说明？', body: text, confirmLabel: '替换', danger: false })) return;
    if (!project.busy && store.output.project === project && (project.commitDrafts.get(branch) ?? '') === message) setMessage(text);
  }
  return <footer className="git-commit">
    <div className="git-row"><span>{conflicts.length ? '请先解决冲突' : count ? `已暂存 ${count} 个文件` : '尚未暂存文件'}</span>
      <button title="用当前模型生成提交说明" disabled={!canWrite} onClick={git.generate}><Icon name="i-spark" />{pending === '生成说明' ? '生成中…' : 'AI'}</button>
      <button aria-label="最近提交说明" title="最近提交说明" disabled={busy || !git.ready} onClick={event => {
        const rect = event.currentTarget.getBoundingClientRect(); void history({ x: rect.left, y: rect.bottom });
      }}><Icon name="i-clock" /></button>
    </div>
    {recent && <Popup point={recent.point} close={() => show(undefined)} items={recent.messages.map(text => [text, () => reuse(text)])} />}
    <textarea aria-label="提交说明" placeholder="提交说明 (⌘ Enter)" rows={3} value={message} disabled={!branch || project.busy}
      onChange={event => setMessage(event.target.value)} onKeyDown={event => {
        if (event.key === 'Enter' && (event.metaKey || event.ctrlKey) && !event.nativeEvent.isComposing) {
          event.preventDefault(); event.stopPropagation(); if (enabled) void git.commit(false);
        }
      }} />
    <div className="git-row git-submit">
      {stageAll ? <button disabled={busy || !branch || !message.trim() || project.dirty} title="暂存并提交所有磁盘修改，包括未跟踪文件" onClick={() => git.commit(false, false, true)}>{pending === '提交' ? '提交中…' : '全部暂存并提交'}</button> :
        <button disabled={!enabled} title={!count ? '没有已暂存的文件' : !message.trim() ? '请填写提交说明' : '仅提交暂存内容'} onClick={() => git.commit(false)}>{pending === '提交' ? '提交中…' : '✓ 提交'}</button>}
      <button disabled={!enabled || !git.canCommitPush} title={!count ? '请先暂存需要推送的文件' : git.canCommitPush ? `提交后推送至 ${git.target}` : '请检查远端、分支及同步状态'} onClick={() => git.commit(true)}>{pending === '提交并推送' ? '提交中…' : pending === '提交后推送' ? '推送中…' : '提交并推送'}</button>
    </div>
  </footer>;
}
