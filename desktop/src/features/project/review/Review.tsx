import { useSyncExternalStore } from 'react';
import { store } from '../../../lib/store';
import type { Project } from '../model';
import { reviewLabel, stats, type ReviewFile } from './model';
import './review.css';

export function showReview(project: Project, file: ReviewFile, index = 0) {
  if (project !== store.output.project) return;
  project.locationRequest = { path: file.path, line: file.blocks[index]?.line ?? 1 };
  project.navigation = 'files';
  project.navHidden = false;
  store.setInspTab('project');
  project.update();
}

export async function resolveReview(project: Project, files: ReviewFile[], accept: boolean, index?: number, undo?: number) {
  if (project !== store.output.project) return;
  try {
    const result = await project.review.decide(files, accept, index, undo);
    if (project !== store.output.project) return;
    const message = result.errors.length ? `${result.done.length ? `已处理 ${result.done.length} 个文件，` : ''}${result.errors[0]}`
      : undo !== undefined ? '已撤销上次审阅' : accept ? '已保留修改' : '已恢复修改前的内容';
    store.toast(message, result.undo ? { label: '撤销', run: () => void resolveReview(project, [], false, undefined, result.id) } : undefined);
    if (!accept && index !== undefined && result.done.length) {
      const next = project.review.files.get(files[0].path);
      if (next) showReview(project, next, Math.min(index, next.blocks.length - 1));
    }
  } catch (reason) { store.toast(reason instanceof Error ? reason.message : String(reason)); }
}

export function Decisions({ project, files, scope, disabled }: { project: Project; files: ReviewFile[]; scope: string; disabled?: boolean }) {
  const locked = disabled || project.busy || project.running;
  const conflict = files.some(file => file.conflict);
  const acceptLabel = conflict && files.length === 1 ? '保留现状' : '全部接受';
  return <div className="review-decisions">
    <button disabled={locked || conflict} aria-label="全部拒绝" data-tip={`拒绝${scope}的全部待审阅修改`} onClick={() => void resolveReview(project, files, false)}><span>全部拒绝</span></button>
    <button disabled={locked || (conflict && files.length > 1)} aria-label={acceptLabel} data-tip={`保留${scope}的当前内容`} onClick={() => void resolveReview(project, files, true)}><span>{acceptLabel}</span></button>
  </div>;
}

export function ReviewFiles({ project, turn }: { project: Project; turn?: string }) {
  useSyncExternalStore(project.subscribe, project.snapshot);
  const files = [...project.review.files.values()].filter(file => !turn || file.turn === turn);
  const first = files.find(file => file.status !== 'missing' && file.status !== 'unavailable');
  if (!turn && project.review.error) return <button className="review-warning" title={project.review.error} onClick={() => void project.review.load()}>无法读取审阅记录 · 重试</button>;
  if (!files.length) return turn && project.review.history.has(turn) ? <small className="review-result">✓ {project.review.history.get(turn)}</small> : null;
  return <section className={turn ? 'review-card' : 'review-files'}>
    <details open={files.length <= 5 || !turn}>
      <summary>{turn ? `本轮修改 · ${files.length} 个文件` : `待审阅 · ${files.length}`} <small>{stats(files)}</small></summary>
      <div>{files.map(file => <div key={file.path} className="review-entry">
        <button title={`${file.path} · ${file.conflict || reviewLabel(file)}`} disabled={file.status === 'missing' || file.status === 'unavailable'} onClick={() => showReview(project, file)}>
          <span>{file.path}</span><small data-status={file.status}>{file.conflict ? reviewLabel(file) : `${file.status === 'rebased' ? `${reviewLabel(file)} · ` : ''}${stats([file])}`}</small>
        </button>
        {file.conflict && files.length > 1 && <button disabled={project.running || project.busy}
          title={`${file.conflict} · 保留当前状态并清除此标记`} onClick={() => void resolveReview(project, [file], true)}>保留</button>}
      </div>)}</div>
    </details>
    <footer>{turn && first && <button onClick={() => showReview(project, first)}>查看修改</button>}
      <Decisions project={project} files={files} scope={turn ? '本轮任务' : '项目'} />
    </footer>
  </section>;
}
