import { useState } from 'react';
import { Dropdown } from '../../../components/Dropdown';
import type { Compare, Git } from './controller';

export function GitManager({ git, compare }: { git: Git; compare: Compare }) {
  const { data, branch, run, blocked, remote, clean, project } = git;
  const [local, rename] = useState('');
  const [name, setName] = useState('origin');
  const [url, address] = useState('');
  if (!data) return <p>{git.error ? '仓库状态不可用' : '正在读取仓库…'}</p>;
  return <div className="project-git-manager git-scroll">
    <small>{branch || '游离 HEAD'} · {data.head.slice(0, 7) || '尚无提交'}</small>
    {!git.ready ? <p>请先在本地分支完成首次提交。</p> : !clean && <small>切换、拉取及恢复储藏需要干净的工作区。</small>}
    <fieldset disabled={blocked}>
      <details open><summary>本地分支 · {data.branches.length}</summary>
        {data.branches.map(item => <div key={item} className="git-row"><span title={item}>{item}</span>
          {item === branch ? <small>当前</small> : <><button disabled={!clean} onClick={() => run('switch_branch', item)}>切换</button><button title="仅删除已合入的分支" onClick={() => run('delete_branch', item)}>删除</button></>}
        </div>)}
        <input aria-label="新分支名称" placeholder="新分支名称" value={local} onChange={event => rename(event.target.value)} />
        <div className="git-row"><button disabled={!local.trim()} onClick={async () => { if (await run('create_branch', local.trim())) rename(''); }}>创建分支</button>
          <button disabled={!local.trim()} onClick={async () => { if (await run('rename_branch', local.trim())) rename(''); }}>重命名当前</button></div>
      </details>
      <details open><summary>远端仓库 · {data.remotes.length}</summary>
        {remote && <><Dropdown label="默认同步远端" placeholder="远端" value={remote.name} choose={git.chooseRemote} items={data.remotes.map(item => ({ value: item.name, label: item.name }))} />
          <small>{remote.url ?? '仅支持不含凭据且读写一致的 HTTPS 远端'}</small>
          <button disabled={!remote.url} onClick={() => run('remove_remote', remote.name, remote.url!)}>移除远端</button></>}
        <details open={!remote}><summary>添加远端</summary>
          <input aria-label="远端名称" placeholder="origin" value={name} onChange={event => setName(event.target.value)} />
          <input aria-label="HTTPS 仓库地址" autoComplete="off" placeholder="https://…/repo.git" value={url} onChange={event => address(event.target.value)} />
          <button disabled={!url.trim() || !name.trim()} onClick={async () => { if (await run('add_remote', name.trim(), url.trim())) { address(''); setName(''); } }}>添加远端</button>
        </details>
      </details>
      <details><summary>远端分支 · {data.remoteBranches.length}</summary>
        {data.remoteBranches.map(item => <div key={item} className="git-row"><span title={item}>{item}</span><button disabled={data.branches.includes(item.slice(item.indexOf('/') + 1))} onClick={() => run('track_branch', item)}>跟踪</button></div>)}
      </details>
      <details><summary>储藏 · {data.stashes.length}</summary>
        <small>仅储藏已跟踪修改。恢复时保留原储藏。</small>
        <button disabled={project.dirty || !git.files.some(file => file.code !== '??')} onClick={() => run('stash')}>储藏修改</button>
        {data.stashes.map((stash, index) => <div key={`${stash.id}:${index}`}><p>{stash.date} · {stash.title}</p>
          <div className="git-row"><button onClick={() => compare('stash_diff', stash.id, `储藏 · ${stash.id.slice(0, 7)}`)}>预览</button>
            <button disabled={!clean} onClick={() => run('apply_stash', stash.id)}>恢复</button><button onClick={() => run('drop_stash', stash.id)}>删除</button></div></div>)}
      </details>
      <details><summary>高级操作</summary>
        <small>将当前暂存内容和以下说明合入上次提交，会改写历史。请勿修订已推送的提交。</small>
        <textarea rows={3} aria-label="修订说明" placeholder="填写新的完整提交说明" value={git.message} onChange={event => git.setMessage(event.target.value)} />
        <button disabled={!git.message.trim() || !!git.conflicts.length} onClick={() => git.commit(false, true)}>修订上次提交…</button>
      </details>
    </fieldset>
  </div>;
}
