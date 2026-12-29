import { useEffect, useState } from 'react';
import { isConflict, type Project } from '../features/project/model';
import { assignedTasks, relativeFile, teamSummary } from '../lib/collaboration';
import type { TaskCard } from '../lib/fixtures';
import { store, useApp } from '../lib/store';
import { colors, teamConfig, teamResult, type Member } from '../lib/team';
import type { ToolCall } from '../lib/types';
import { memberSummary, teamSummary as codingSummary, type CodingTeam } from '../lib/web-run-state';
import { Icon } from './icons';
import './team-activity.css';

const labels: Record<string,string> = {read_file:'读取', write_file:'写入', edit_file:'编辑', grep:'搜索内容', glob:'查找文件', list_dir:'列出目录'};

export function CodingTeamActivity({team}: {team:CodingTeam}) {
  return <details className="mcp-activity" open={team.stage === 'incomplete'}>
    <summary>{codingSummary(team)}</summary>
    {team.members.map(member => <div key={member.name}>{memberSummary(member)}</div>)}
  </details>;
}

function showTask(task: TaskCard) {
  store.output.runTarget = `task:${task.id}`;
  store.setInspTab('run');
}

function Role({task, role}: {task: TaskCard; role?: Member}) {
  return <span className="team-identity"><Icon name={role?.icon ?? 'i-spark'} style={{color:role && colors[role.color]}} />
    <b>{task.collaboration?.name || role?.name || task.agentType}</b></span>;
}

function currentStep(task: TaskCard) {
  const step = task.collaboration?.steps.at(-1);
  if (!task.terminal && step?.success === null) return `正在${labels[step.tool] ?? '执行工具'} ${step.path?.split('/').pop() ?? ''}`;
  return task.title;
}

export function TeamActivity({tools}: {tools: ToolCall[]}) {
  const app = useApp();
  const tasks = assignedTasks(tools, store.teamTasks(tools));
  if (!tasks.length) return null;
  const active = tasks.filter(task => !task.terminal);
  const roles = teamConfig(app.config).members;
  if (!active.length) return <button className="team-summary" onClick={() => showTask(tasks.find(task => task.state !== 'done') ?? tasks[0])}>
    <Icon name={tasks.every(task => task.state === 'done') ? 'i-check' : 'i-tasks'} />{teamSummary(tasks)} · 详情</button>;
  return <section className="team-live" aria-label="本轮协作">
    <div><b>正在协作</b><span>{tasks.length-active.length}/{tasks.length} 已结束</span></div>
    {tasks.map(task => <button key={task.id} onClick={() => showTask(task)} title={`查看任务：${task.title}`}>
      <Role task={task} role={roles.find(role => role.id === task.agentType)} />
      <span>{currentStep(task)}</span><small data-state={task.state}>{task.stateLabel}</small>
    </button>)}
  </section>;
}

export function useProjectKey(root?: string) {
  const [key, setKey] = useState<{root:string; hash:string}>();
  useEffect(() => {
    if (!root || !crypto.subtle) return;
    let active = true;
    void crypto.subtle.digest('SHA-256', new TextEncoder().encode(root)).then(bytes => {
      const hash = Array.from(new Uint8Array(bytes), byte => byte.toString(16).padStart(2,'0')).join('');
      if (active) setKey({root, hash});
    }).catch(() => undefined);
    return () => { active = false; };
  }, [root]);
  return key?.root === root ? key?.hash : undefined;
}

function TaskFiles({task, project}: {task: TaskCard; project?: Project}) {
  const files = task.collaboration?.files.filter(relativeFile) ?? [];
  if (!files.length) return null;
  function open(path: string, diff?: 'working' | 'staged' | 'new_diff') {
    if (!project || store.output.project !== project) return;
    project.locationRequest = {path, line:1, diff};
    store.setInspTab('project');
    project.update();
  }
  return <div className="team-files">修改文件 · {files.length}
    {files.map(path => {
      const code = project?.status?.files.find(file => file.path === path)?.code;
      return <div key={path}><button disabled={!project} title={project ? `打开 ${path}` : '请打开对应项目'} onClick={() => open(path)}>{path}</button>
        {code && !isConflict(code) && <>
          {code[0] !== ' ' && code !== '??' && <button onClick={() => open(path,'staged')}>暂存差异</button>}
          {code[1] !== ' ' && <button onClick={() => open(path,code === '??' ? 'new_diff' : 'working')}>工作区差异</button>}
        </>}
      </div>;
    })}
  </div>;
}

export function TeamTasks({tasks}: {tasks: TaskCard[]}) {
  const app = useApp();
  const project = store.output.project;
  const key = useProjectKey(project?.root);
  const roles = teamConfig(app.config).members;
  const running = app.sessions.find(item => item.id === app.activeId)?.state === 'run';
  const ended = tasks.filter(task => task.terminal).length;
  return <div className="insp-sec">
    <h4>协作任务 · {ended}/{tasks.length} 已结束</h4>
    <progress className="team-progress" aria-label="协作任务进度" value={ended} max={tasks.length} />
    {tasks.map(task => {
      const role = roles.find(item => item.id === task.agentType);
      const trace = task.collaboration;
      const route = [trace?.provider,trace?.model].filter(Boolean).join(' / ');
      return <article className="team-task" key={task.id} data-run-id={`task:${task.id}`} tabIndex={-1}>
        <div><Role task={task} role={role} /><small data-state={task.state}>{task.stateLabel}</small></div>
        <b>{task.title}</b>
        {route && <div className="tl-desc">{route}</div>}
        <div className="tl-desc">{[task.foot[0], !task.terminal && (task.stage || task.foot[1]), task.totalTools !== undefined && `${task.totalTools} 次工具调用`, task.totalTokens !== undefined && `${task.totalTokens} tokens`].filter(Boolean).join(' · ')}</div>
        <details><summary>任务详情</summary>
          {task.desc && <div className="tl-desc team-result">{task.desc}</div>}
          {!!trace?.steps.length && <ol>{trace.calls > trace.steps.length && <li>仅显示最近 {trace.steps.length} 次</li>}
            {trace.steps.map((step,index) => <li key={trace.calls-trace.steps.length+index}>
              <span>{labels[step.tool] ?? step.tool} {step.path}</span>
              <small>{step.success === null ? task.terminal ? '未确认' : '执行中' : `${step.success ? '完成' : '失败'} · ${step.elapsed_ms ?? 0} ms`}</small>
            </li>)}
          </ol>}
          <TaskFiles task={task} project={key && key === trace?.project ? project : undefined} />
          {task.result && <div className="tl-desc team-result">{teamResult(task.result)}</div>}
          {task.error && <div className="tl-desc team-result">{task.error}</div>}
        </details>
        {!task.terminal && <button className="btn" disabled={!!app.pending[`task:cancel:${task.id}`]} onClick={() => void store.cancelTask(task.id)}>停止</button>}
        {task.terminal && task.state !== 'done' && role?.enabled && task.desc && <button className="btn" disabled={running || store.historyOnly || !!trace?.project && trace.project !== key} onClick={() => store.send(`请重新执行以下分工，先检查上次执行的结果：\n${task.desc}`, [], role.id)}>重试</button>}
      </article>;
    })}
  </div>;
}
