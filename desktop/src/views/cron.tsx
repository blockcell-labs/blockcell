import { useMemo, useState } from 'react';
import { Icon } from '../components/icons';
import { Busy, Empty, LoadError, Modal, Skeleton } from '../components/ui';
import { store, useApp } from '../lib/store';
import { untilTime } from '../lib/format';
import type { CronRow } from '../lib/fixtures';

const FILTERS = [
  { id: 'all', label: '全部' },
  { id: 'on', label: '已启用' },
  { id: 'off', label: '已暂停' },
] as const;

export function CronView() {
  const app = useApp();
  const filter = app.filters.cron ?? 'all';
  const [creating, setCreating] = useState(false);
  const [detailId, setDetail] = useState<string | null>(null);
  const detail = app.cron.find(job => job.id === detailId);

  const load = app.loads.cron;
  const firstLoad = app.live && load.loading && app.cron.length === 0;

  const counts = useMemo(() => {
    const on = app.cron.filter((c) => c.on).length;
    return { all: app.cron.length, on, off: app.cron.length - on };
  }, [app.cron]);

  const list = app.cron.filter(job =>
    (filter === 'all' || job.on === (filter === 'on')) &&
    store.matchesPageQuery(job.name, job.desc, job.expr, job.message),
  );

  // 「接下来 24 小时」按网关给的 nextRunAtMs 排，没有绝对时间的（at 任务已过期等）不列
  const upcoming = useMemo(() => {
    const horizon = Date.now() + 24 * 3600 * 1000;
    return app.cron
      .filter((c) => c.on && typeof c.nextAt === 'number' && c.nextAt > 0 && c.nextAt <= horizon)
      .sort((a, b) => (a.nextAt ?? 0) - (b.nextAt ?? 0))
      .slice(0, 8)
      .map((c) => ({
        id: `${c.id}-${c.nextAt}`,
        t: new Date(c.nextAt as number).toLocaleTimeString('zh-CN', {
          hour: '2-digit',
          minute: '2-digit',
          hour12: false,
        }),
        name: c.name,
        tag: untilTime(c.nextAt),
      }));
  }, [app.cron]);

  const failed = app.cron.filter(job => /fail|error/i.test(job.lastStatus ?? ''));

  return (
    <section className="view">
      <div className="view-head split">
        <div className="seg">
          {FILTERS.map((f) => (
            <button
              key={f.id}
              className={filter === f.id ? 'on' : ''}
              onClick={() => store.setFilter('cron', f.id)}
            >
              {f.label} {counts[f.id]}
            </button>
          ))}
        </div>
        <div style={{ display: 'flex', gap: 6, alignItems: 'center' }}>
          {load.loading && app.cron.length > 0 && <Busy label="刷新中" />}
          <button className="btn" onClick={() => store.refresh('cron')} disabled={load.loading}>
            <Icon name="i-refresh" style={{ width: 12, height: 12, verticalAlign: -2 }} /> 刷新
          </button>
          <button className="btn primary" onClick={() => setCreating(true)}>
            <Icon name="i-plus" style={{ width: 12, height: 12, verticalAlign: -2 }} /> 新建定时任务
          </button>
        </div>
      </div>

      {app.live && load.error && (
        <LoadError
          message={`定时任务没取到：${load.error}`}
          retrying={load.loading}
          onRetry={() => store.refresh('cron')}
        />
      )}

      {firstLoad && (
        <div style={{ marginBottom: 10 }}>
          <Skeleton rows={3} height={54} />
        </div>
      )}

      {list.map((task) => {
        const toggling = app.pending[`cron:toggle:${task.id}`];
        const running = app.pending[`cron:run:${task.id}`];
        const deleting = app.pending[`cron:delete:${task.id}`];
        return (
          <div className={`cron-row${task.on ? '' : ' off'}`} key={task.id}>
            <span className="cron-ico">
              <Icon name={task.on ? 'i-clock' : 'i-stop'} />
            </span>
            <span className="c-txt">
              <b>{task.name}</b>
              <span>{task.desc}</span>
            </span>
            <span className="cron-expr" title="触发规则">
              {task.expr}
            </span>
            <span className="cron-next">
              <em>{task.next}</em>
              <i>{task.on ? task.nextIn : '已暂停'}</i>
            </span>
            <button
              className={`switch${task.on ? ' on' : ''}`}
              aria-label={task.on ? '暂停' : '启用'}
              aria-pressed={task.on}
              disabled={toggling}
              onClick={() => void store.toggleCron(task.id, !task.on)}
            />
            <button
              className="btn"
              onClick={() => void store.runCron(task.id)}
              disabled={running}
              title={task.on ? '立即触发一次' : '已暂停的任务也能手动触发'}
            >
              {running ? '触发中…' : '立即运行'}
            </button>
            <button
              className="btn ghost"
              onClick={() => setDetail(task.id)}
              title="看这条任务的完整字段"
            >
              详情
            </button>
            <button
              className="btn ghost danger-text"
              onClick={() => void store.deleteCron(task.id)}
              disabled={deleting}
              title="删除"
            >
              <Icon name="i-x" />
            </button>
          </div>
        );
      })}

      {!firstLoad && list.length === 0 && (
        <Empty
          icon="i-clock"
          title={app.cron.length === 0 ? '还没有定时任务' : '这个筛选下没有任务'}
          hint={
            app.cron.length === 0
              ? '定时任务由网关的 cron 服务调度；关掉窗口也会继续跑，失败会通知你。'
              : '切到「全部」看看。'
          }
          action={
            <button className="btn primary" onClick={() => setCreating(true)}>
              新建一个
            </button>
          }
        />
      )}

      <div className="cols">
        <div className="panel">
          <div className="panel-head">
            <b>接下来 24 小时</b>
            <span>{upcoming.length} 次</span>
          </div>
          <div className="panel-body">
            {upcoming.length === 0 ? (
              <div className="tl-empty">24 小时内没有排定的触发。</div>
            ) : (
              <div className="upcoming">
                {upcoming.map((u) => (
                  <div className="up-item" key={u.id}>
                    <span className="t">{u.t}</span>
                    <span className="n">{u.name}</span>
                    <span className="tag">{u.tag}</span>
                  </div>
                ))}
              </div>
            )}
          </div>
        </div>

        <div className="panel">
          <div className="panel-head">
            <b>调度概览</b>
            <span>来自 /v1/cron</span>
          </div>
          <div className="panel-body">
            <div className="run-row">
              <span className="st" style={{ background: 'var(--green)' }} />
              <span className="r-txt">
                <b>已启用</b>
                <span>到点会触发，失败按网关策略重试</span>
              </span>
              <span className="r-time">{counts.on}</span>
            </div>
            <div className="run-row">
              <span className="st" style={{ background: 'var(--fg-4)' }} />
              <span className="r-txt">
                <b>已暂停</b>
                <span>不自动触发，可手动「立即运行」</span>
              </span>
              <span className="r-time">{counts.off}</span>
            </div>
            <div className="run-row">
              <span className="st" style={{ background: failed.length ? 'var(--red)' : 'var(--blue)' }} />
              <span className="r-txt">
                <b>上次失败</b>
                <span>{failed.length ? failed.map((f) => f.name).join('、') : '没有失败记录'}</span>
              </span>
              <span className="r-time">{failed.length}</span>
            </div>
          </div>
        </div>
      </div>

      {creating && <CreateCronModal onClose={() => setCreating(false)} />}
      {detail && (
        <CronDetail
          job={detail}
          onClose={() => setDetail(null)}
        />
      )}
    </section>
  );
}

function CreateCronModal({ onClose }: { onClose: () => void }) {
  const app = useApp();
  const [name, setName] = useState('');
  const [message, setMessage] = useState('');
  const [mode, setMode] = useState('daily');
  const [time, setTime] = useState('09:00');
  const [expr, setExpr] = useState('0 0 9 * * MON-FRI');
  const [minutes, setMinutes] = useState('30');
  const busy = Boolean(app.pending['cron:create']);

  const [hour, minute] = time.split(':').map(Number);
  const rule = mode === 'cron' ? expr.trim() : `0 ${minute} ${hour} * * ${mode === 'weekdays' ? 'MON-FRI' : '*'}`;
  const validRule = mode === 'every' ? /^\d+$/.test(minutes) && Number(minutes) >= 1 && Number(minutes) <= 525600
    : mode === 'cron' ? /^[\dA-Za-z*?,/-]+(?:\s+[\dA-Za-z*?,/-]+){5}$/.test(rule) : Boolean(time);
  const valid = name.trim() && message.trim() && validRule;

  async function submit(): Promise<void> {
    if (!valid || busy) return;
    const ok = await store.createCron({
      name: name.trim(),
      message: message.trim(),
      cronExpr: mode === 'every' ? undefined : rule,
      everySeconds: mode === 'every' ? Number(minutes) * 60 : undefined,
    });
    if (ok) onClose();
  }

  return (
    <Modal
      title="新建定时任务"
      sub="创建定时提醒，到点发送提醒内容，不会自动执行技能。"
      onClose={onClose}
      width={480}
      footer={
        <>
          <span className="spacer" />
          <button className="btn" onClick={onClose}>
            取消
          </button>
          <button className="btn primary" onClick={() => void submit()} disabled={!valid || busy}>
            {busy ? '创建中…' : '创建'}
          </button>
        </>
      }
    >
      <div className="field">
        <label>名称</label>
        <input value={name} placeholder="例如：晨会提醒" onChange={(e) => setName(e.target.value)} />
      </div>
      <div className="field">
        <label>提醒内容</label>
        <textarea
          rows={3}
          value={message}
          placeholder="例如：准备今天的晨会资料"
          onChange={(e) => setMessage(e.target.value)}
        />
      </div>
      <div className="field">
        <label>触发方式</label>
        <select aria-label="触发方式" value={mode} onChange={event => setMode(event.target.value)}>
          <option value="daily">每天</option>
          <option value="weekdays">周一至周五</option>
          <option value="every">固定间隔</option>
          <option value="cron">高级 · Cron 表达式</option>
        </select>
      </div>
      {mode === 'cron' ? (
        <div className="field">
          <label>Cron 表达式（6 段：秒 分 时 日 月 周）</label>
          <input value={expr} onChange={(e) => setExpr(e.target.value)} />
          <span className="hint">{validRule ? '按服务调度时区执行，具体规则由服务校验。' : '请填写六段，例如 0 0 9 * * MON-FRI（周一至周五 09:00）'}</span>
        </div>
      ) : mode === 'every' ? (
        <div className="field">
          <label>间隔（分钟）</label>
          <input
            value={minutes}
            inputMode="numeric"
            onChange={event => setMinutes(event.target.value)}
          />
          <span className="hint">{validRule ? `每 ${Number(minutes)} 分钟提醒，首次在一个间隔后。` : '请输入 1 至 525600 的整数。'}</span>
        </div>
      ) : (
        <div className="field">
          <label>提醒时间</label>
          <input type="time" aria-label="提醒时间" value={time} onChange={event => setTime(event.target.value)} />
          <span className="hint">{time ? `${mode === 'daily' ? '每天' : '周一至周五'} ${time} 提醒，以服务调度时区为准。` : '请选择时间'}</span>
        </div>
      )}
    </Modal>
  );
}

/**
 * 定时任务详情。
 * 网关没有「单个任务的运行历史」接口（只有 lastRunAtMs / lastStatus），
 * 所以这里只展示列表里能拿到的真实字段，不编时间线。
 */
function CronDetail({ job, onClose }: { job: CronRow; onClose: () => void }) {
  const app = useApp();
  const toggling = app.pending[`cron:toggle:${job.id}`];
  const running = app.pending[`cron:run:${job.id}`];
  const deleting = app.pending[`cron:delete:${job.id}`];
  const failed = /fail|error/i.test(job.lastStatus ?? '');

  const rows: [string, React.ReactNode][] = [
    ['状态', job.on ? '已启用' : '已暂停'],
    ['触发规则', <span className="mono">{job.expr}</span>],
    ['任务类型', job.payloadKind === 'reminder' ? '提醒' : job.payloadKind === 'script' ? '技能' : job.payloadKind === 'agent' ? '智能体' : '—'],
    ['调度时区', job.timezone || '服务默认时区'],
    ['下次触发', job.next],
    ['倒计时', job.on ? job.nextIn : '已暂停'],
    [
      '上次触发',
      <span style={{ color: failed ? 'var(--red)' : undefined }}>
        {job.last}
        {job.lastStatus ? `（${job.lastStatus}）` : ''}
      </span>,
    ],
    ['任务 ID', <span className="mono">{job.id}</span>],
  ];

  return (
    <Modal
      title={job.name}
      sub="定时任务详情"
      width={520}
      onClose={onClose}
      footer={
        <>
          <button
            className="btn danger"
            disabled={deleting}
            onClick={() => void store.deleteCron(job.id)}
          >
            删除
          </button>
          <span className="spacer" />
          <button className="btn" disabled={toggling} onClick={() => void store.toggleCron(job.id, !job.on)}>
            {job.on ? '暂停' : '启用'}
          </button>
          <button className="btn primary" disabled={running} onClick={() => void store.runCron(job.id)}>
            {running ? '触发中…' : '立即运行'}
          </button>
        </>
      }
    >
      <div className="field">
        <label>{job.payloadKind === 'reminder' ? '提醒内容' : '任务内容'}</label>
        <p style={{ fontSize: 12, lineHeight: 1.7, color: 'var(--fg-2)' }}>
          {job.message || job.desc || '（无指令）'}
        </p>
      </div>
      <div className="cron-detail">
        {rows.map(([label, value]) => (
          <div className="cd-row" key={label}>
            <span>{label}</span>
            <b>{value}</b>
          </div>
        ))}
      </div>
      <span className="hint">
        这里只显示最近一次触发状态，触发时间按本机时区显示。
      </span>
    </Modal>
  );
}
