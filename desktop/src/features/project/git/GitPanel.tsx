import { Icon } from '../../../components/icons';
import type { Project } from '../model';
import { Dropdown } from '../../../components/Dropdown';
import { useGit, type Git, type Compare } from './controller';
import { GitChanges } from './GitChanges';
import { GitCommit } from './GitCommit';
import { GitHistory } from './GitHistory';
import { GitManager } from './GitManager';
import { countLabel } from './policy';
import './git.css';

const pages = [['changes', '更改'], ['history', '历史'], ['manage', '管理']] as const;

function GitToolbar({ git, compare }: { git: Git; compare: Compare }) {
  const { project, data, branch, remote, target, sync, clean, blocked, run, view } = git;
  const fetched = project.gitFetched.get(git.key);
  const failure = project.gitFailed.get(git.key);
  const minutes = fetched ? Math.max(0, Math.floor((Date.now() - fetched) / 60000)) : 0;
  const age = failure ? '更新失败' : git.missing ? '远端无此分支' : !fetched ? '尚未获取' : minutes ? `${minutes} 分钟前` : '刚刚';
  const unavailable = blocked || !remote?.url || !!project.gitFetching;
  const pullHint = git.missing ? '远端不存在此分支' : !clean ? '请先保存并提交或储藏修改' : sync.diverged ? '分支已分叉，无法快进' : `仅快进拉取 ${target}${remote?.behind ? ` · ${remote.behind} 个提交` : ''}`;
  const pushHint = sync.diverged ? '分支已分叉，请先处理分叉' : remote?.behind ? '请先拉取远端更改' : sync.synced ? '没有待推送的提交' : git.publish ? `发布到 ${target} 并设置上游` : `推送 ${remote?.ahead ?? 0} 个提交至 ${target}`;
  const fetching = project.gitPending === '获取' || project.gitFetching === git.key;
  return <header className="git-toolbar">
    <div className="git-row git-branch-picker"><Icon name="i-branch" />
      <Dropdown label="分支" searchable placeholder={data ? branch || '游离 HEAD' : '正在读取分支…'} disabled={!data || git.busy}
        value={`local:${branch}`} items={[
          ...(data?.branches ?? []).map(name => ({ value: `local:${name}`, label: name, disabled: branch === name || !clean })),
          ...(data?.remoteBranches ?? []).map(name => ({ value: `track:${name}`, label: `跟踪 ${name}`, disabled: data?.branches.includes(name.slice(name.indexOf('/') + 1)) })),
          { value: 'manage', label: '＋ 创建 / 管理分支…' },
        ]} choose={value => {
          if (value === 'manage') return view('manage');
          if (value.startsWith('track:')) void run('track_branch', value.slice(6));
          else void run('switch_branch', value.slice(6));
        }} />
    </div>
    {data && <div className="git-row git-meta">
      {!remote ? <button onClick={() => view('manage')}>＋ 添加远端</button> : !remote.url ? <button onClick={() => view('manage')}>检查 HTTPS 远端</button> :
        <><span title={`${target} · ${remote.url}`}>{target}</span><small data-failed={!!failure} title={failure || (fetched ? `最近同步 ${new Date(fetched).toLocaleString()}` : '数字基于本地跟踪记录，Fetch 可更新')}>{age}</small></>}
    </div>}
    {remote?.url && <div className="git-row git-sync" aria-live="polite">
      <button disabled={unavailable} title={`获取 ${target}，不修改工作区`} onClick={() => run('fetch')}>{fetching ? '获取中…' : 'Fetch'}</button>
      <button disabled={unavailable || !clean || sync.diverged || git.missing} title={pullHint} onClick={() => run('pull')}>{project.gitPending === '快进拉取' ? '拉取中…' : <>↓ Pull{!!remote.behind && <b>{countLabel(remote.behind)}</b>}</>}</button>
      <button disabled={git.busy || !git.canPush} title={pushHint} onClick={() => run(git.publish ? 'publish' : 'push')}>{['推送','发布分支'].includes(project.gitPending) ? '推送中…' : git.publish ? '发布分支' : <>↑ Push{!!remote.ahead && <b>{countLabel(remote.ahead)}</b>}</>}</button>
    </div>}
    {sync.diverged && <button className="git-warning" onClick={() => compare('git_graph', '', '提交图')}>分支已分叉 · 查看提交图</button>}
  </header>;
}

export function GitPanel({ project, open, compare, active }: { project: Project; open: (path: string) => void; compare: Compare; active: boolean }) {
  const git = useGit(project, active);
  const view = project.gitView;
  const notice = project.gitError || git.error || project.gitNotice;
  return <section className="git-panel" aria-label="源代码管理">
    <div className="git-row git-title"><strong>源代码管理</strong>
      <button aria-label="刷新 Git" title="刷新本地状态" disabled={project.busy} onClick={() => { project.gitNotice = ''; void project.refresh(); }}><Icon name="i-refresh" /></button>
    </div>
    <div className="git-row git-tabs" role="tablist" aria-label="源代码管理页面">
      {pages.map(([id, name], index) => <button key={id} type="button" role="tab" aria-selected={view === id} tabIndex={view === id ? 0 : -1}
        onKeyDown={event => {
          if (!['ArrowLeft','ArrowRight'].includes(event.key)) return;
          event.preventDefault(); const next = (index + (event.key === 'ArrowLeft' ? 2 : 1)) % 3;
          git.view(pages[next][0]); event.currentTarget.parentElement?.querySelectorAll('button')[next]?.focus();
        }} onClick={() => git.view(id)}>{name}{id === 'changes' && !!git.files.length && <small>{git.files.length}</small>}</button>)}
    </div>
    {project.gitPending ? (view !== 'changes' || !['获取', '快进拉取', '推送', '发布分支', '提交', '提交并推送', '提交后推送', '生成说明'].includes(project.gitPending)) && <div role="status">{project.gitPending}中…</div> : notice && <div role="alert">{notice}
      {git.canRetry && notice === project.gitNotice && <button disabled={git.busy} title={git.target} onClick={() => git.run(git.publish ? 'publish' : 'push')}>重新推送</button>}</div>}
    {!project.info.trusted ? <p>只读模式下不执行 Git。</p> : project.gitError ? null : !project.status ? <p>请打开 Git 仓库根目录。</p> :
      <div role="tabpanel" className="git-page">
        {view === 'changes' && <><GitToolbar git={git} compare={compare} /><GitChanges git={git} open={open} compare={compare} /><GitCommit git={git} /></>}
        {view === 'history' && <GitHistory git={git} compare={compare} />}
        {view === 'manage' && <GitManager git={git} compare={compare} />}
      </div>}
  </section>;
}
