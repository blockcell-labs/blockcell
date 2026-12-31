import { lazy, Suspense, useContext, useEffect, useMemo, useState } from 'react';
import { RunElapsed } from '../components/run-elapsed';
import { Icon } from '../components/icons';
import { store, useApp } from '../lib/store';
import type { Artifact } from '../lib/artifacts';
import { ToolCard } from '../components/tool-card';
import type { CodeLocation } from '../lib/types';
import { codingActivity, latestPlan } from '../lib/tool-events';
import { taskBelongsTo } from '../lib/history';
import { TeamTasks } from '../components/team-activity';
import { SessionStats } from './session-stats';
import { TraceContext, matchTurn } from './trace-data';
import { Trajectory } from './trajectory';
import { approvalsOf, decision } from '../lib/approval';
import { association } from '../features/project/sessions';
import { choose } from '../features/project/navigator';

const OutputWorkspace = lazy(() => import('./output-workspace'));
const ProjectPanel = lazy(() => import('../features/project/Panel'));

export function Inspector({ files }: { files: Artifact[] }) {
  const [maximized, maximize] = useState(false);
  const [width, resize] = useState(() => {
    try { return Number(localStorage.getItem('output-width')) || 0; } catch { return 0; }
  });
  const [chatWidth, resizeChat] = useState(() => {
    try { return Number(localStorage.getItem('project-chat-width')) || 0; } catch { return 0; }
  });
  function rememberChat(value: number, save = true) {
    const next = value ? Math.min(800, Math.max(320, Math.round(value))) : 0;
    resizeChat(next);
    if (!save) return;
    try {
      if (next) localStorage.setItem('project-chat-width', String(next));
      else localStorage.removeItem('project-chat-width');
    } catch { return; }
  }
  const app = useApp();
  const project = store.output.project;
  const linked = !project && !store.historyOnly && association(app.sessions.find(session => session.id === app.activeId)?.chatId ?? app.activeId, app.agentId);
  const coding = app.inspTab === 'project';
  const locateCode = project ? (target: CodeLocation) => {
    if (store.output.project !== project) return;
    project.locationRequest = target;
    store.setInspTab('project');
    project.update();
  } : undefined;
  const outputOnly = !project && app.inspTab === 'out';
  const [visitedRun, visitRun] = useState(false);
  useEffect(() => {
    if (project && app.inspTab === 'run') visitRun(true);
    if (!project) visitRun(false);
  }, [project, app.inspTab]);
  useEffect(() => {
    if (!project) return;
    project.revealChat = () => maximize(false);
    return () => { delete project.revealChat; };
  }, [project]);
  const sizeLabel = maximized ? '还原面板' : '放大面板';
  useEffect(() => {
    if (!maximized) return;
    const restore = (event: KeyboardEvent) => {
      if (event.key !== 'Escape' || event.defaultPrevented || event.isComposing ||
          document.querySelector('[aria-modal="true"], [role="menu"], .tray, .palette')) return;
      maximize(false);
    };
    document.addEventListener('keydown', restore);
    return () => document.removeEventListener('keydown', restore);
  }, [maximized]);
  const messages = app.messages[app.activeId] ?? [];
  let position = messages.length - 1;
  while (position >= 0 && messages[position].role !== 'assistant') position--;
  const last = messages[position];
  const tools = last?.tools ?? [];
  const plan = latestPlan(tools) ?? last?.plan ?? [];
  const completed = plan.filter(step => step.status === 'completed').length;
  const activity = codingActivity(tools.at(-1));
  const session = app.sessions.find(item => item.id === app.activeId);
  const related = session ? app.tasks.filter(task => taskBelongsTo(task, session)) : [];
  const tasks = related.filter(task => !task.terminal && !task.agentType);
  const teamTasks = store.teamTasks(messages.flatMap(message => message.tools ?? []));
  const activeTeam = teamTasks.filter(task => !task.terminal).length;
  const previous = messages.slice(0, position).filter(message => message.tools?.length || message.approval || message.plan?.length);
  const runTarget = store.output.runTarget;
  const trace = useContext(TraceContext);
  const traced = !!trace?.turns.length;
  const selected = runTarget && messages.find(message => message.id === runTarget);
  const traceTarget = runTarget?.startsWith('trace:') ? runTarget.slice(6)
    : selected && trace ? matchTurn(trace.turns, selected)?.id : undefined;
  const [expanded, expand] = useState(false);
  const targetingHistory = !!runTarget && previous.some(message=>message.id===runTarget);
  useEffect(() => {
    if (!runTarget || app.inspTab !== 'run') return;
    if (traceTarget) { delete store.output.runTarget; return; }
    if (trace?.loading && !traced) return;
    const target = Array.from(document.querySelectorAll<HTMLElement>('.insp-run [data-run-id]')).find(item => item.dataset.runId === runTarget);
    if (target) {
      const history = target.closest('details');
      if (history) history.open = true;
      const details = target.querySelector('details');
      if (runTarget.startsWith('task:') && details) details.open = true;
      target.scrollIntoView({ block: 'nearest' });
      target.focus({ preventScroll: true });
    }
    delete store.output.runTarget;
  });
  const approvals = last ? approvalsOf(last) : [];

  // 上下文面板要显示技能/记忆，这两个数据源平时只有对应页面才加载，进这一页时按需补一次
  useEffect(() => {
    if (app.inspTab !== 'ctx' || !app.live) return;
    store.ensureLoaded('skills');
    store.ensureLoaded('memory');
  }, [app.inspTab, app.live, app.agentId]);

  const { turns, calls, changes, rows, chars } = useMemo(() => {
    let turns = messages[0]?.history?.count ?? 0;
    let calls = 0, changes = 0, rows = 0, chars = 0;
    if (app.inspTab === 'ctx') for (const message of messages) {
      if (message.role === 'user' && !message.history?.count) turns++;
      if (!message.history && !message.compressedText) {
        rows++;
        chars += message.text.length;
      }
      for (const tool of message.tools ?? []) {
        calls++;
        changes += tool.changes?.length ?? 0;
      }
    }
    return { turns, calls, changes, rows, chars };
  }, [messages, app.inspTab]);
  const enabledSkills = app.inspTab === 'ctx' ? app.skills.filter(skill => skill.status === 'on').length : 0;
  const memoryTotal = app.memoryStats?.total_active;

  return (
    <aside className={`insp${project ? ' project-inspector' : outputOnly ? ' output-mode' : ''}${maximized ? ' maximized' : ''}`} aria-label="检查器"
      style={project ? { width: `max(400px, calc(var(--project-space) - ${chatWidth ? `${chatWidth}px` : 'var(--chat-default)'}))` } : outputOnly && width ? { width: `clamp(320px, ${width}px, var(--output-max))` } : undefined}>
      {project && !maximized && <div className="output-split" role="separator" aria-label="调整项目宽度" tabIndex={0}
        aria-orientation="vertical" title="拖动调整聊天与项目宽度，双击重置" onDoubleClick={() => rememberChat(0)}
        onKeyDown={event => {
          if (!['ArrowLeft', 'ArrowRight', 'Home'].includes(event.key)) return;
          event.preventDefault();
          const pane = event.currentTarget.parentElement!.previousElementSibling!.getBoundingClientRect();
          rememberChat(event.key === 'Home' ? 0 : pane.width + (event.key === 'ArrowLeft' ? -16 : 16));
        }} onPointerDown={event => event.currentTarget.setPointerCapture(event.pointerId)}
        onPointerMove={event => {
          if (!event.currentTarget.hasPointerCapture(event.pointerId)) return;
          const pane = event.currentTarget.parentElement!.previousElementSibling!.getBoundingClientRect();
          rememberChat(Math.max(320, Math.min(window.innerWidth - 400, event.clientX) - pane.left), false);
        }} onLostPointerCapture={() => rememberChat(chatWidth)} />}
      {outputOnly && !maximized && <div className="output-split" role="separator" aria-label="调整产出宽度"
        onPointerDown={event => event.currentTarget.setPointerCapture(event.pointerId)}
        onPointerMove={event => {
          if (event.currentTarget.hasPointerCapture(event.pointerId)) resize(Math.max(320, window.innerWidth - event.clientX));
        }} onPointerUp={() => { try { localStorage.setItem('output-width', String(width)); } catch { return; } }} />}

      <div className="insp-head" onDoubleClick={event => {
        if (!(event.target as Element).closest('button')) maximize(value => !value);
      }}>
        {(
          [
            ...(project ? [['project', '项目'] as const] : []),
            ['run', '运行'],
            ['ctx', '上下文'],
            ['out', '产出'],
          ] as const
        ).map(([id, label]) => (
          <button
            key={id}
            className={`insp-tab${app.inspTab === id ? ' on' : ''}`}
            onClick={() => id === 'out' ? store.browseArtifacts('landing') : store.setInspTab(id)}
          >
            {label}{id === 'out' && files.length > 0 ? ` ${files.length}` : ''}
            {id === 'run' && activeTeam > 0 && <span className="team-count" title={`${activeTeam} 个协作任务进行中`}>{activeTeam}</span>}
          </button>
        ))}
        <span className="spacer" />
        <button className="icon-btn" title={sizeLabel} aria-label={sizeLabel} onClick={() => maximize(!maximized)}>
          <Icon name={maximized ? 'i-restore' : 'i-expand'} />
        </button>
        <button className="icon-btn" title="收起面板 ⌘I" aria-label="收起面板" onClick={() => store.setInspector(false)}>
          <Icon name="i-x" />
        </button>
      </div>

      {!!messages[0]?.history?.remaining && (app.inspTab==='out' || (app.inspTab==='run' && !traced)) &&
        <button className="btn" disabled={app.pending['older-tools']} onClick={()=>void store.loadOlderTools()}>
          {app.pending['older-tools'] ? '正在读取…' : `加载更早的运行与产出（${Math.min(100,messages[0].history.remaining)} 轮）`}
        </button>}
      {project && <Suspense fallback={coding && <div className="insp-empty">打开项目…</div>}>
        <ProjectPanel key={project.info.id} project={project} active={coding} />
      </Suspense>}
      {(app.inspTab === 'run' || (project && visitedRun)) && (
          <div className="insp-body insp-run" hidden={app.inspTab !== 'run'}>
            {!!teamTasks.length && <TeamTasks tasks={teamTasks} />}
            {(!traced || !!plan.length || !!tasks.length || approvals.some(entry => !entry.resolution)) && <div className="insp-sec" data-run-id={last?.id} tabIndex={-1}>
              {!traced && <h4>运行时间线</h4>}
              <div className="timeline">
                {!!plan.length && <div className="run-plan">
                  <div className="tl-top"><b>任务计划</b><span>{plan.some(step => step.status) ? `已完成 ${completed}/${plan.length}` : `共 ${plan.length} 步`}</span></div>
                  {plan.map(step => <div key={step.n} className={`run-step ${step.status ?? ''}`}>
                    <span>{step.status === 'completed' ? '✓' : step.n}</span><span>{step.title}</span><span>{step.desc}</span>
                  </div>)}
                </div>}
                {!traced && activity && <div className="tl-desc">{activity}</div>}
                {!traced && tools.filter(tool => !tool.plan).map(tool => <ToolCard key={tool.id} tool={tool} onLocate={locateCode} />)}
                {approvals.filter(entry => !traced || !entry.resolution).map(entry => <div key={entry.requestId} className="tl-desc">{entry.title ?? entry.tool} · {decision(entry)}</div>)}
                {tasks.map(task => <div key={task.id} className="tl-item run">
                  <div className="tl-top"><b>{task.title}</b><span className="ms">{task.progress === null ? task.stateLabel : `${task.progress}%`}</span></div>
                  <div className="tl-desc">{task.stage || task.foot[1]}{task.totalTools !== undefined && ` · ${task.totalTools} 次工具调用`}</div>
                </div>)}
                {!plan.length && !tools.some(tool => !tool.plan) && !approvals.length && !tasks.length && !teamTasks.length && (
                  <div className="tl-empty">
                    {trace?.loading ? '正在读取运行轨迹…' : '暂无运行轨迹或工具记录。'}
                  </div>
                )}
              </div>
            </div>}
            {trace?.failed && <button className="btn" onClick={() => trace.refresh.current()}>轨迹读取失败 · 重试</button>}
            {traced ? <Trajectory data={trace} target={traceTarget ? {id:traceTarget} : undefined} locate={locateCode} visible={app.inspTab === 'run'} /> : <div className="insp-sec">
              {previous.length > 0 && <details className="run-history" onToggle={event=>expand(event.currentTarget.open)}>
                <summary>历史执行 · {previous.length} 轮</summary>
                {(expanded || targetingHistory) && previous.map(message => <section key={message.id} data-run-id={message.id} tabIndex={-1}>
                  <h4>{message.text.slice(0, 42) || message.time || '历史执行'}</h4>
                  {message.plan?.map(step => <div key={step.n} className="tl-desc">{step.title} · {step.desc}</div>)}
                  {message.tools?.map(tool => <ToolCard key={tool.id} tool={tool} onLocate={locateCode} stub={message} session={session} />)}
                  {approvalsOf(message).map(entry => <div key={entry.requestId} className="tl-desc">{entry.title ?? entry.tool} · {decision(entry)}</div>)}
                </section>)}
              </details>}
              <h4>本次运行</h4>
              <div className="ctx-card">
                <div className="ctx-row">
                  <span>智能体</span>
                  <b>{app.agentId}</b>
                </div>
                <div className="ctx-row">
                  <span>模型</span>
                  <b>{store.modelLabel}</b>
                </div>
                <div className="ctx-row">
                  <span>会话权限</span>
                  <b>{store.permissionLabel}</b>
                </div>
                <div className="ctx-row">
                  <span>工具调用</span>
                  <b>{tools.length}</b>
                </div>
                <div className="ctx-row">
                  <span>耗时</span>
                  <b>{app.runSince !== null ? <RunElapsed since={app.runSince} /> : '—'}</b>
                </div>
              </div>
            </div>}
          </div>
        )}

        {app.inspTab === 'ctx' && (
          <div className="insp-body insp-context">
            <SessionStats key={session?.chatId} agent={app.agentId} sessionId={session?.serverId}
              chatId={session?.chatId} live={app.live} running={app.runSince !== null || !!app.remoteTurn}
              turns={turns} tools={calls} rows={rows} chars={chars} partial={!!messages[0]?.history?.remaining} />
            <div className="insp-sec">
              <h4>智能体资源</h4>
              <div className="ctx-card">
                <div className="ctx-row">
                  <span>技能</span>
                  <b>
                    {app.loads.skills.at === null
                      ? '读取中…'
                      : `${enabledSkills} / ${app.skills.length} 个已启用`}
                  </b>
                </div>
                <div className="ctx-row">
                  <span>记忆</span>
                  <b>{memoryTotal === undefined ? '读取中…' : `${memoryTotal} 条`}</b>
                </div>
                <div className="ctx-row">
                  <span>智能体</span>
                  <b>{app.agentId}</b>
                </div>
                <div className="ctx-row">
                  <span>文件变更{messages[0]?.history?.remaining ? '（已加载）' : ''}</span>
                  <b>{changes} 项</b>
                </div>
              </div>
            </div>
          </div>
        )}
      {files.length > 0 && <Suspense fallback={null}>
        <OutputWorkspace files={files} agent={app.agentId} visible={app.inspTab === 'out'} toggleSize={() => maximize(!maximized)} revealChat={() => maximize(false)} />
      </Suspense>}
      {app.inspTab === 'out' && !files.length && <div className="insp-empty output-empty"><Icon name="i-files" />
        {linked ? <><b>此会话关联了本地项目</b><button className="btn" onClick={() => void choose(linked, undefined, 'out')}>重新关联并查看产出</button></>
          : <><b>暂无产出</b>生成的网页、文档和图片会在这里预览。</>}
      </div>}
    </aside>
  );
}
