import { ActionMenu, PageActions, RefreshAction } from '../components/page-actions';
import { ContextTarget } from '../components/context-menu';
import { useEffect, useState } from 'react';
import { Dropdown } from '../components/Dropdown';
import { taskRanges, taskSummary, taskWindow } from '../lib/activity';
import { Busy, Empty, LoadError, Modal, Skeleton } from '../components/ui';
import { store, useApp } from '../lib/store';
import { copyText } from '../lib/clipboard';
import type { TaskCard } from '../lib/fixtures';

const PILL: Record<string, string> = { run: 'run', wait: 'wait', done: 'blue', fail: 'rust', cancelled: 'idle' };

const FILTERS = [
  { id: 'all', label: '全部' },
  { id: 'run', label: '运行中' },
  { id: 'wait', label: '排队中' },
  { id: 'done', label: '已完成' },
  { id: 'fail', label: '失败' },
  { id: 'cancelled', label: '已取消' },
] as const;

export function TasksView() {
  const app = useApp();
  const [detailId, setDetail] = useState<string | null>(null);
  const detail = app.tasks.find(task => task.id === detailId);
  useEffect(() => { setDetail(null); }, [app.agentId]);
  // 左侧列表与页内分段共用同一个筛选条件，点哪边都一致
  const filter = app.filters.tasks ?? 'all';

  const load = app.loads.tasks;
  const firstLoad = app.live && load.loading && app.tasks.length === 0;

  const range = app.filters.taskRange ?? 'all';
  const tasks = taskWindow(app.tasks, range);
  const summary = taskSummary(tasks);
  const counts: Record<string, number> = { all: tasks.length };
  for (const task of tasks) counts[task.state] = (counts[task.state] ?? 0) + 1;
  const list = tasks.filter(task => (filter === 'all' || task.state === filter) &&
    store.matchesPageQuery(task.title, task.desc, task.id, task.agent, task.stateLabel, task.result ?? '', task.error ?? '', store.taskSource(task), ...task.tags));
  const failures = new Map<string, number>();
  if (filter === 'fail') for (const task of list) {
    const reason = task.error?.split('\n')[0].trim() || '未记录原因';
    failures.set(reason, (failures.get(reason) ?? 0) + 1);
  }

  return (
    <section className="view">
      <div className="view-head split">
        <div className="seg">
          {FILTERS.map((f) => (
            <button
              key={f.id}
              className={filter === f.id ? 'on' : ''}
              onClick={() => store.setFilter('tasks', f.id)}
            >
              {f.label} {counts[f.id] ?? 0}
            </button>
          ))}
        </div>
        <PageActions>
          <Dropdown label="任务创建时间" items={taskRanges} value={range} choose={value => store.setFilter('taskRange', value)}/>
          {load.loading && app.tasks.length > 0 && <Busy label="刷新中" />}
          <RefreshAction loading={load.loading} refresh={() => store.refresh('tasks')} />
          <ActionMenu label="任务操作">
            <button role="menuitem" disabled={!list.some(task => task.state === 'run' || task.state === 'wait')}
              onClick={() => void store.stopLoadedTasks(false, list)}>停止列表中的全部任务</button>
          </ActionMenu>
        </PageActions>
      </div>

      {!firstLoad && tasks.length > 0 && <p className="hint">已加载任务 · 成功率 {summary.success}（{summary.done} 项成功，{summary.ended - summary.done} 项失败） · 按创建时间统计</p>}
      {failures.size > 0 && <details className="panel task-failures"><summary className="panel-head">失败原因分布 · {failures.size} 类</summary>
        <div className="panel-body">{[...failures].sort((left,right) => right[1] - left[1]).map(([reason, count]) =>
          <p key={reason} style={{overflowWrap:'anywhere'}}>{count} 次 · {reason}</p>)}</div></details>}

      {app.live && load.error && (
        <LoadError
          message={`任务列表没取到：${load.error}`}
          retrying={load.loading}
          onRetry={() => store.refresh('tasks')}
        />
      )}

      {firstLoad && (
        <div className="grid-tasks">
          <Skeleton rows={1} height={132} />
          <Skeleton rows={1} height={132} />
          <Skeleton rows={1} height={132} />
        </div>
      )}

      {!firstLoad && (
        <div className="grid-tasks">
          {list.map((task) => {
            const stopping = app.pending[`task:cancel:${task.id}`];
            const deleting = app.pending[`task:delete:${task.id}`];
            const details = () => { store.markActivityRead(task.id); setDetail(task.id); };
            const canStop = task.state === 'run' || task.state === 'wait';
            return (
              <ContextTarget key={task.id} label="任务操作" items={[
                ['查看详情', details],
                !!task.sessionId && ['打开会话', () => store.openTaskSession(task)],
                !!task.result && ['复制结果', () => void copyText(task.result!, '结果')],
                !!task.error && ['复制错误信息', () => void copyText(task.error!, '错误信息')],
                canStop && ['停止', () => void store.cancelTask(task.id), stopping, true],
              ]}><article className="task-card">
                <div className="task-top">
                  <b title={task.desc || task.title}>{task.title}</b>
                  <span className={`pill ${PILL[task.state]}`}>
                    {task.state === 'run' && <span className="live" />}
                    {task.stateLabel}
                  </span>
                </div>
                <div className="task-meta">
                  <span className="tag">{store.taskSource(task)}</span>
                  <span className="tag">{task.agent}</span>
                  {task.tags.filter(tag => tag !== task.originChannel && tag !== 'general').map((tag) => (
                    <span className="tag" key={tag}>
                      {tag}
                    </span>
                  ))}
                </div>
                {task.progress !== null && <div className="progress" role="progressbar" aria-label={task.title} aria-valuenow={task.progress}>
                  <i style={{ width: `${task.progress}%` }} />
                </div>}
                <div className="task-foot">
                  <span>{task.foot[0]}</span>
                  <span className="mono">{task.stage || task.foot[1]}{task.stage && task.progress !== null && ` · ${task.progress}%`}</span>
                </div>
                <div style={{ display: 'flex', gap: 6, flexWrap: 'wrap' }}>
                  {canStop && (
                    <button
                      className="btn"
                      onClick={() => void store.cancelTask(task.id)}
                      disabled={stopping}
                    >
                      {stopping ? '停止中…' : '停止'}
                    </button>
                  )}
                  <button className="btn" onClick={details}>
                    详情
                  </button>
                  {task.sessionId && (
                    <button className="btn ghost" onClick={() => store.openTaskSession(task)}>
                      打开会话
                    </button>
                  )}
                  {task.terminal && (
                    <button
                      className="btn danger"
                      onClick={() => void store.deleteTask(task.id)}
                      disabled={deleting}
                    >
                      {deleting ? '删除中…' : '删除'}
                    </button>
                  )}
                </div>
              </article></ContextTarget>
            );
          })}
        </div>
      )}

      {!firstLoad && list.length === 0 && (
        <Empty
          icon="i-tasks"
          title={app.tasks.length === 0 ? '还没有任务' : '这个筛选下没有任务'}
          hint={
            app.tasks.length === 0
              ? '智能体执行的后台任务会显示在这里。'
              : '换个筛选条件看看。'
          }
        />
      )}

      {detail && <TaskDetail task={detail} onClose={() => setDetail(null)} />}
    </section>
  );
}

export function TaskDetail({ task, onClose }: { task: TaskCard; onClose: () => void }) {
  return (
    <Modal
      title={task.title}
      sub={task.stateLabel}
      onClose={onClose}
      width={560}
      footer={
        <>
          <span className="mono" style={{ fontSize: 10.5, color: 'var(--fg-3)' }}>
            {task.id}
          </span>
          <span className="spacer" />
          {task.sessionId && (
            <button
              className="btn"
              onClick={() => {
                if (store.openTaskSession(task)) onClose();
              }}
            >
              打开会话
            </button>
          )}
          <button className="btn" onClick={onClose}>
            关闭
          </button>
        </>
      }
    >
      <div className="field">
        <label>任务描述</label>
        <p style={{ fontSize: 12, lineHeight: 1.7, color: 'var(--fg-2)' }}>
          {task.desc || task.title}
        </p>
      </div>
      <div className="field-row">
        <div className="field">
          <label>智能体</label>
          <span className="set-val" style={{ alignSelf: 'flex-start' }}>
            {task.agent}
            {task.agentType ? ` · ${task.agentType}` : ''}
          </span>
        </div>
        <div className="field">
          <label>进度</label>
          <span className="set-val" style={{ alignSelf: 'flex-start' }}>
            {task.progress === null ? '未报告百分比' : `${task.progress}%`}
          </span>
        </div>
      </div>
      {task.stage && <p>{task.stage}</p>}
      {task.totalTools !== undefined && <p>工具调用 {task.totalTools} 次{task.totalTokens !== undefined && ` · ${task.totalTokens} tokens`}</p>}
      {task.result && (
        <div className="field">
          <label>结果</label>
          <pre className="task-pre">{task.result}</pre>
          <button className="btn" onClick={() => void copyText(task.result ?? '', '结果')}>复制结果</button>
        </div>
      )}
      {task.error && (
        <div className="field">
          <label>错误</label>
          <pre className="task-pre err">{task.error}</pre>
          <button className="btn" onClick={() => void copyText(task.error ?? '', '错误信息')}>复制错误信息</button>
        </div>
      )}
      {!task.result && !task.error && (
        <p style={{ fontSize: 11.5, color: 'var(--fg-3)' }}>
          这条任务还没有产出。运行中的任务可以点「停止」中断，或回到会话看过程。
        </p>
      )}
    </Modal>
  );
}
