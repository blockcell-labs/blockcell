import { useEffect, useMemo, useRef, useState } from 'react';
import { TaskDetail } from '../views/tasks';
import { approvalsOf } from '../lib/approval';
import { Icon, type IconName } from '../components/icons';
import { Modal } from '../components/ui';
import { relativeTime } from '../lib/format';
import { store, useApp } from '../lib/store';
import type { TaskCard } from '../lib/fixtures';

interface TrayItem {
  id: string;
  kind: 'alert' | 'run' | 'ok';
  icon: IconName;
  title: string;
  sub: string;
  time: string;
  open: () => void;
  task?: TaskCard;
  unread?: boolean;
}

const sections = { alert: '待处理', run: '进行中', ok: '已完成' };
const groups = Object.keys(sections) as TrayItem['kind'][];

export function Tray() {
  const app = useApp();
  const panel = useRef<HTMLDivElement>(null);
  const [filter, select] = useState<TrayItem['kind'] | 'all'>('all');
  const [detail, showDetail] = useState<string>();
  const [reminderId, showReminder] = useState<string>();
  useEffect(() => { showDetail(undefined); showReminder(undefined); }, [app.agentId]);
  useEffect(() => {
    if (!app.tray) { select('all'); return; }
    const previous = document.activeElement;
    panel.current?.focus({ preventScroll: true });
    const outside = (event: Event) => {
      if (event.target instanceof Element && !event.target.closest('#tray-panel, [aria-controls="tray-panel"]')) {
        store.setTray(false);
      }
    };
    document.addEventListener('pointerdown', outside, true);
    document.addEventListener('focusin', outside, true);
    return () => {
      document.removeEventListener('pointerdown', outside, true);
      document.removeEventListener('focusin', outside, true);
      if (document.activeElement === document.body && previous instanceof HTMLElement) previous.focus({ preventScroll: true });
    };
  }, [app.tray]);

  const items = useMemo<TrayItem[]>(() => {
    if (!app.tray) return [];
    const out: TrayItem[] = [];

    for (const reminder of app.cronInbox) {
      if (!reminder.unread) continue;
      out.push({id:`reminder-${reminder.id}`, kind:'alert', icon:'i-clock', unread:true,
        title:`定时提醒 · ${reminder.name}`, sub:reminder.message.slice(0, 100), time:relativeTime(reminder.createdAtMs),
        open:() => { showReminder(reminder.id); void store.readCronReminders([reminder.id]); }});
    }

    for (const [sessionId, list] of Object.entries(app.messages)) {
      for (const msg of list) {
        for (const approval of approvalsOf(msg).filter(entry => !entry.resolution)) out.push({
          id: `approval-${approval.requestId}`,
          kind: 'alert',
          icon: 'i-shield',
          title: `${approval.title ?? approval.tool} 等待授权`,
          sub: approval.paths?.length
            ? `涉及 ${approval.paths.slice(0, 2).join('、')}`
            : approval.why.slice(0, 40),
          time: msg.time || '刚刚',
          open: () => store.selectSession(sessionId),
        });
      }
    }

    for (const { agent, count } of store.backgroundApprovals) {
      out.push({ id: `agent-${agent}`, kind: 'alert', icon: 'i-shield', title: `${agent} · ${count} 个待审批`,
        sub: '切换到该智能体查看，不会自动批准', time: '', open: () => {
          store.setAgent(agent);
          store.setTray(true);
        } });
    }

    const activity = store.activity;
    for (const session of activity.sessions) {
      const failed = session.notice === 'failed';
      const running = !session.notice;
      out.push({ id: `session-${session.id}`, kind: running ? 'run' : failed ? 'alert' : 'ok', unread: !running,
        icon: running ? 'i-play' : failed ? 'i-x' : 'i-check', title: session.title,
        sub: `${store.sessionSource(session)} · ${running ? '正在执行' : failed ? '会话执行失败' : '会话已有新回复'}`,
        time: session.time, open: () => { store.selectSession(session.id); store.markActiveSessionRead(); } });
    }

    for (const task of activity.tasks) {
      const kind = task.state === 'fail' ? 'alert' : task.state === 'done' ? 'ok' : 'run';
      const progress = task.state === 'run' && task.progress !== null ? ` ${task.progress}%` : '';
      out.push({ id: `task-${task.id}`, kind, task, unread: task.unread,
        icon: kind === 'alert' ? 'i-x' : kind === 'ok' ? 'i-check' : task.state === 'wait' ? 'i-clock' : 'i-play',
        title: task.title, time: task.foot[0],
        sub: [store.taskSource(task), task.stateLabel + progress, task.stage].filter(Boolean).join(' · '),
        open: () => { store.markActivityRead(task.id); showDetail(task.id); } });
    }
    return out;
  }, [app.tray, app.messages, app.sessions, app.tasks, app.cronInbox, app.agentId, app.activeId, app.view, store.totalApprovals]);

  const reminder = app.cronInbox.find(item => item.id === reminderId);
  if (reminder) return <Modal title={reminder.name} sub="定时提醒" onClose={() => showReminder(undefined)}>
    <small>{new Date(reminder.createdAtMs).toLocaleString('zh-CN')}</small>
    <p style={{whiteSpace:'pre-wrap',overflowWrap:'anywhere'}}>{reminder.message}</p>
  </Modal>;

  const selected = detail && app.tasks.find(task => task.id === detail);
  if (selected) return <TaskDetail task={selected} onClose={() => showDetail(undefined)} />;
  if (!app.tray) return null;
  const unread = items.some(item => item.unread && (item.kind !== 'alert' || item.id.startsWith('reminder-')));
  const visible = filter === 'all' ? items : items.filter(item => item.kind === filter);
  const load = app.loads.tasks;
  return (
    <div className="tray show" role="dialog" aria-label="工作动态" id="tray-panel" ref={panel} tabIndex={-1}>
      <div className="tray-head">
        <b>工作动态</b>
        {store.totalApprovals > 0 && <span className="pill wait">{store.totalApprovals} 个待审批</span>}
        <button title="标记提醒和结果为已读，保留失败与审批" disabled={!unread || app.pending['cron:read']} onClick={() => store.markActivityRead()}>全部已读</button>
      </div>
      <div className="tray-filters" role="group" aria-label="动态筛选">
        <button aria-pressed={filter === 'all'} onClick={() => select('all')}>全部</button>
        {groups.map(kind => <button key={kind} aria-pressed={filter === kind} onClick={() => select(kind)}>
          {sections[kind]} <span>{items.filter(item => item.kind === kind).length}</span>
        </button>)}
      </div>
      <div className="tray-body" key={filter}>
        {load.error && <div className="tl-empty">任务刷新失败，请重试</div>}
        {app.cronInboxError && <div className="tl-empty">提醒同步失败，请刷新重试</div>}
        {!visible.length && !load.error && !app.cronInboxError && <div className="tl-empty">
          {load.loading && !load.at ? '正在加载…' : filter === 'all' ? '全部处理完' : `暂无${sections[filter]}的动态`}
        </div>}
        {groups.map(kind => {
          const rows = visible.filter(item => item.kind === kind);
          if (!rows.length) return null;
          return <section key={kind}>
            {filter === 'all' && <h4>{sections[kind]}</h4>}
            {rows.map(item => {
              const task = item.task;
              const stopping = task && app.pending[`task:cancel:${task.id}`];
              return <div key={item.id} className={`tray-item ${kind}${item.unread ? ' unread' : ''}`}>
                <button className="tray-open" onClick={() => { store.setTray(false); item.open(); }}>
                  <span className="t-ico"><Icon name={item.icon} /></span>
                  <span className="t-txt"><b title={item.title}>{item.title}</b><span>{item.sub}</span></span>
                  <span className="t-time">{item.time}</span>
                </button>
                {task && kind === 'run' && <button className="tray-stop" disabled={stopping} title={`停止：${item.title}`}
                  onClick={() => void store.cancelTask(task.id)}>{stopping ? '停止中' : '停止'}</button>}
                {task && kind === 'alert' && <button className="tray-stop" title="忽略这次失败，保留任务记录"
                  onClick={() => store.markActivityRead(task.id)}>忽略</button>}
              </div>;
            })}
          </section>;
        })}
      </div>
      <div className="tray-foot">
        <button className="btn" disabled={load.loading} onClick={() => { store.refresh('tasks'); void store.refreshCronInbox(); }}>刷新</button>
        <button className="btn" onClick={() => {
          store.setView('tasks'); store.setFilter('tasks', 'all'); store.setFilter('taskRange', 'all'); store.setPageQuery('');
        }}>查看全部任务记录</button>
      </div>
    </div>
  );
}

export function Toast() {
  const app = useApp();
  const toast = app.toast;
  // 淡出时 toast 已经置空，文案会立刻消失、只剩一个空药丸在渐隐 —— 留住上一条文案
  const lastMsg = useRef('');
  useEffect(() => {
    if (toast) lastMsg.current = toast.msg;
  }, [toast]);
  return (
    <div className={`toast${toast ? ' show' : ''}`} role="status" aria-live="polite">
      <Icon name="i-check" />
      <span>{toast?.msg ?? lastMsg.current}</span>
      {toast?.action && (
        <button
          className="toast-act show"
          onClick={() => {
            toast.action?.run();
            store.clearToast();
          }}
        >
          {toast.action.label}
        </button>
      )}
    </div>
  );
}
