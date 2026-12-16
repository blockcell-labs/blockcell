import { useEffect, useMemo, useRef } from 'react';
import { approvalsOf } from '../lib/approval';
import { Icon, type IconName } from '../components/icons';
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
}

export function Tray() {
  const app = useApp();
  const panel = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!app.tray) return;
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

  // 托盘只列真实存在的事：待审批的卡片 + 任务列表里的运行中/失败项
  const items = useMemo<TrayItem[]>(() => {
    if (!app.tray) return [];
    const out: TrayItem[] = [];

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

    for (const task of app.tasks) {
      if (out.length >= 6) break;
      if (task.state === 'run') {
        out.push({
          id: `run-${task.id}`,
          kind: 'run',
          icon: 'i-play',
          title: task.title,
          sub: task.foot[1] || '正在执行',
          time: task.foot[0],
          open: () => openTask(task),
        });
      } else if (task.state === 'fail') {
        out.push({
          id: `fail-${task.id}`,
          kind: 'alert',
          icon: 'i-x',
          title: task.title,
          sub: task.foot[1] || '执行失败',
          time: task.foot[0],
          open: () => openTask(task),
        });
      } else if (task.state === 'wait') {
        out.push({
          id: `wait-${task.id}`,
          kind: 'alert',
          icon: 'i-clock',
          title: task.title,
          sub: '排队中',
          time: task.foot[0],
          open: () => openTask(task),
        });
      }
    }

    return out.slice(0, 6);
  }, [app.tray, app.messages, app.tasks, app.agentId, store.totalApprovals]);

  function openTask(task: TaskCard): void {
    if (task.sessionId) store.openTaskSession(task);
    else store.setView('tasks');
  }

  if (!app.tray) return null;

  return (
    <div className="tray show" role="dialog" aria-label="托盘面板" id="tray-panel" ref={panel} tabIndex={-1}>
      <div className="tray-head">
        <b>待我处理</b>
        <span className={`pill ${items.length > 0 ? 'wait' : 'run'}`}>
          {store.totalApprovals > 0 ? `${store.totalApprovals} 个待审批` : items.length > 0 ? `${items.length} 条待看` : '全部处理完'}
        </span>
      </div>
      <div className="tray-body">
        {items.length === 0 && (
          <div className="tl-empty" style={{ padding: '14px 12px' }}>
            当前没有待处理的审批或已加载任务。
          </div>
        )}
        {items.map((item) => (
          <button
            className={`tray-item ${item.kind}`}
            key={item.id}
            onClick={() => {
              store.setTray(false);
              item.open();
            }}
          >
            <span className="t-ico">
              <Icon name={item.icon} />
            </span>
            <span className="t-txt">
              <b>{item.title}</b>
              <span>{item.sub}</span>
            </span>
            <span className="t-time">{item.time}</span>
          </button>
        ))}
      </div>
      <div className="tray-foot">
        <button className="btn" onClick={() => store.refresh('tasks')}>
          刷新
        </button>
        <button
          className="btn primary"
          onClick={() => {
            store.setView('tasks');
            store.setTray(false);
          }}
        >
          查看全部任务
        </button>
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
