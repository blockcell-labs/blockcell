import { Dropdown } from '../components/Dropdown';
import { ContextTarget } from '../components/context-menu';
import { PageActions, RefreshAction } from '../components/page-actions';
import { useEffect, useMemo, useState } from 'react';
import { Icon } from '../components/icons';
import { Busy, Empty, LoadError, Modal, Skeleton } from '../components/ui';
import { store, useApp } from '../lib/store';
import { API } from '../lib/api';
import { untilTime } from '../lib/format';
import { cronSchedule, describeSchedule, groupRuns, localDateTime, matchesCronStatus, parseReminder, weekdays } from '../lib/cron-schedule';
import { copyText } from '../lib/clipboard';
import { visibleInterval } from '../lib/visibility';
import './cron.css';
import type { CronRow } from '../lib/fixtures';
import type { CronPolicy } from '../lib/api';

const defaultPolicy: CronPolicy = {timeoutMinutes:15, maxRetries:4};
const runLabels = {ok:'成功', deliveryFailed:'投递失败', error:'执行失败', cancelled:'已取消', timedOut:'执行超时'};

function policyText(policy: CronPolicy) {
  if (!policy.maxRetries) return '不重试，首次失败后暂停';
  const delay = policy.fixedDelayMinutes ? `固定 ${policy.fixedDelayMinutes} 分钟`
    : `${Array.from({length:policy.maxRetries}, (_, index) => 2 ** index).join('、')} 分钟`;
  return `最多重试 ${policy.maxRetries} 次 · ${delay}`;
}

function executionState(job: CronRow) {
  if (job.running) {
    const elapsed = job.startedAtMs ? Math.max(0, Math.floor((Date.now() - job.startedAtMs) / 1000)) : 0;
    return job.cancelling ? '正在取消…' : `运行中 · ${Math.floor(elapsed / 60)}分${elapsed % 60}秒`;
  }
  if (job.requiresReview) return '执行结果未知 · 待核实';
  if (job.waitingRetry) return `等待第 ${job.failures} 次重试`;
  if (job.failures && !job.on && job.failures > (job.policy ?? defaultPolicy).maxRetries) return '失败后已自动暂停';
  if (job.lastStatus === 'timedOut') return '执行超时';
  if (job.lastStatus === 'deliveryFailed') return '投递失败 · 未重放';
  if (job.lastStatus === 'error') return '执行失败';
  if (job.lastStatus === 'cancelled') return '上次已取消';
  return '';
}

function CronAction({job, primary = false, menu = false}: {job:CronRow; primary?:boolean; menu?:boolean}) {
  const {pending} = useApp();
  const busy = ['run','retry','cancel','toggle','delete'].some(action => pending[`cron:${action}:${job.id}`]);
  const style = menu ? undefined : primary ? 'btn primary' : 'btn';
  const role = menu ? 'menuitem' : undefined;
  if (job.running) return <button role={role} className={menu ? 'danger' : 'btn danger-text'} disabled={busy || job.cancelling || !job.activeRunId}
    title="请求停止本次执行，已完成的操作无法撤销" onClick={() => void store.cancelCron(job)}>
    {job.cancelling || pending[`cron:cancel:${job.id}`] ? '正在取消…' : job.activeRunId ? '取消执行' : '运行中…'}
  </button>;
  if (job.requiresReview || (!job.on && !!job.failures)) return <button role={role} className={style} disabled={busy}
    onClick={() => void store.toggleCron(job.id, true)}>{job.requiresReview ? '核实并恢复' : '恢复运行'}</button>;
  if (job.waitingRetry) return <button role={role} className={style} disabled={busy || (job.nextAt ?? 0) <= Date.now()}
    title="提前原定重试，不额外执行一次" onClick={() => void store.retryCron(job)}>{(job.nextAt ?? 0) <= Date.now() ? '等待调度' : '立即重试'}</button>;
  return <button role={role} className={style} disabled={busy} onClick={() => void store.runCron(job.id)}
    title="手动执行一次，不改变原计划">{pending[`cron:run:${job.id}`] ? '提交中…' : '立即运行'}</button>;
}

const FILTERS = [
  { id: 'all', label: '全部' },
  { id: 'on', label: '已启用' },
  { id: 'off', label: '已暂停' },
  { id: 'running', label: '运行中' },
  { id: 'attention', label: '需关注' },
] as const;

const taskTypes = [
  {value:'all', label:'全部类型'}, {value:'reminder', label:'提醒'},
  {value:'agent', label:'AI 任务'}, {value:'script', label:'技能任务'},
];

export function CronView() {
  const app = useApp();
  const filter = app.filters.cron ?? 'all';
  const [type, setType] = useState('all');
  const [creating, setCreating] = useState(false);
  const [editing, setEditing] = useState<CronRow>();
  useEffect(() => {
    setCreating(false);
    setEditing(undefined);
    setDetail(null);
    setInboxOpen(false);
    setType('all');
  }, [app.agentId]);
  const [inboxOpen, setInboxOpen] = useState(false);
  const unread = app.cronInbox.filter(item => item.unread);
  const [detailId, setDetail] = useState<string | null>(null);
  const detail = app.cron.find(job => job.id === detailId);

  const load = app.loads.cron;
  const firstLoad = app.live && load.loading && load.at === null && app.cron.length === 0;
  const hasRunning = app.cron.some(job => job.running);
  useEffect(() => {
    if (!app.live || app.conn !== 'ready') return;
    return visibleInterval(() => {
      if (!store.getSnapshot().loads.cron.loading) store.refresh('cron');
    }, hasRunning ? 3000 : 15000);
  }, [app.live, app.conn, hasRunning]);

  const counts = useMemo(() => {
    const on = app.cron.filter((c) => c.on).length;
    return { all: app.cron.length, on, off: app.cron.length - on };
  }, [app.cron]);

  const candidates = app.cron.filter(job =>
    (type === 'all' || (job.payloadKind ?? 'reminder') === type) &&
    store.matchesPageQuery(job.name, job.desc, job.expr, job.message, job.skillName, describeSchedule(job.expr), job.lastError),
  );
  const list = candidates.filter(job => matchesCronStatus(job, filter));

  function clearFilters() {
    setType('all');
    store.setFilter('cron', 'all');
    store.setPageQuery('');
  }

  // 「接下来 24 小时」按网关给的 nextRunAtMs 排，没有绝对时间的（at 任务已过期等）不列
  const upcoming = useMemo(() => {
    const now = Date.now();
    const horizon = now + 24 * 3600 * 1000;
    return app.cron
      .filter((c) => c.on && typeof c.nextAt === 'number' && c.nextAt > now && c.nextAt <= horizon)
      .sort((a, b) => (a.nextAt ?? 0) - (b.nextAt ?? 0))
      .slice(0, 8)
      .map((c) => ({
        id: c.id,
        day: new Date(c.nextAt as number).toDateString() === new Date(now).toDateString() ? '今天' : '明天',
        t: new Date(c.nextAt as number).toLocaleTimeString('zh-CN', {
          hour: '2-digit',
          minute: '2-digit',
          hour12: false,
        }),
        name: c.name,
        tag: untilTime(c.nextAt),
      }));
  }, [app.cron]);

  const failed = app.cron.filter(job => matchesCronStatus(job, 'attention'));

  return (
    <section className="view">
      <div className="view-head split cron-filters">
        <div className="seg">
          {FILTERS.map((f) => (
            <button
              key={f.id}
              aria-pressed={filter === f.id}
              className={filter === f.id ? 'on' : ''}
              onClick={() => store.setFilter('cron', f.id)}
            >
              {f.label} {candidates.filter(job => matchesCronStatus(job, f.id)).length}
            </button>
          ))}
        </div>
        <Dropdown label="任务类型筛选" items={taskTypes} value={type} choose={setType} />
        <PageActions>
          {load.loading && app.cron.length > 0 && <Busy label="刷新中" />}
          <RefreshAction loading={load.loading} refresh={() => { store.refresh('cron'); void store.refreshCronInbox(); }} />
          {app.live && <button className="btn" onClick={() => { setInboxOpen(true); void store.refreshCronInbox(); }}>
            <Icon name="i-clock"/>提醒收件箱{app.cronInboxError ? <span className="pill wait">同步失败</span>
              : unread.length > 0 && <span className="pill wait">{unread.length}</span>}
          </button>}
          <button className="btn primary" onClick={() => setCreating(true)}>
            <Icon name="i-plus" style={{ width: 12, height: 12, verticalAlign: -2 }} /> 新建定时任务
          </button>
        </PageActions>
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
        const toggleDisabled = toggling || task.cancelling || task.requiresReview;
        const editDisabled = !app.live || task.running || running || task.requiresReview || toggling || deleting;
        return (
          <ContextTarget key={task.id} label="定时任务操作" menu={<>
            <button role="menuitem" onClick={() => setDetail(task.id)}>查看详情</button>
            <button role="menuitem" disabled={editDisabled} onClick={() => setEditing(task)}>编辑</button>
            <CronAction job={task} menu />
            {!task.requiresReview && (task.on || !task.failures || task.running) && <button role="menuitem" disabled={toggleDisabled}
              onClick={() => void store.toggleCron(task.id, !task.on)}>{task.on ? '暂停' : '恢复'}</button>}
            <button role="menuitem" className="danger" disabled={deleting} onClick={() => void store.deleteCron(task.id)}>删除</button>
          </>}><div className={`cron-row${task.on ? '' : ' off'}`}>
            <span className="cron-ico">
              <Icon name={task.on ? 'i-clock' : 'i-stop'} />
            </span>
            <span className="c-txt">
              <b title={task.name}>{task.name}</b>
              <span title={task.desc}>{task.payloadKind === 'agent' ? 'AI 任务 · ' : task.payloadKind === 'script' ? `技能 · ${task.skillName ?? ''} · ` : '提醒 · '}{task.desc}</span>
              {executionState(task) && <span className={!task.running && matchesCronStatus(task,'attention') ? 'cron-failure' : ''}
                title={task.lastError}>{executionState(task)}</span>}
            </span>
            <span className="cron-expr" title={task.expr}>
              {describeSchedule(task.expr)}
            </span>
            <span className="cron-next">
              <em>{task.on ? task.next : '—'}</em>
              <i>{task.requiresReview ? '待核实' : task.on ? task.nextIn : '已暂停'}</i>
            </span>
            <button
              className={`switch${task.on ? ' on' : ''}`}
              aria-label={task.on ? '暂停' : '启用'}
              aria-pressed={task.on}
              disabled={toggleDisabled}
              onClick={() => void store.toggleCron(task.id, !task.on)}
            />
            <CronAction job={task} />
            <button
              className="btn ghost"
              onClick={() => setDetail(task.id)}
              title="看这条任务的完整字段"
            >
              详情
            </button>
            <button
              className="btn ghost"
              title="编辑定时任务"
              aria-label={`编辑 ${task.name}`}
              disabled={editDisabled}
              onClick={() => setEditing(task)}
            >
              <Icon name="i-edit" />
            </button>
            <button
              className="btn ghost danger-text"
              onClick={() => void store.deleteCron(task.id)}
              disabled={deleting}
              title="删除"
            >
              <Icon name="i-x" />
            </button>
          </div></ContextTarget>
        );
      })}

      {!firstLoad && !load.error && list.length === 0 && (
        <Empty
          icon="i-clock"
          title={app.cron.length === 0 ? '还没有定时任务' : '这个筛选下没有任务'}
          hint={
            app.cron.length === 0
              ? '网关运行时才会调度。隐藏到托盘后可继续运行，完全退出或电脑休眠时暂停。'
              : '试试其他类型、状态或搜索词。'
          }
          action={
            app.cron.length ? <button className="btn" onClick={clearFilters}>清空筛选</button> : <button className="btn primary" onClick={() => setCreating(true)}>
              新建一个
            </button>
          }
        />
      )}

      <div className="cols">
        <div className="panel">
          <div className="panel-head">
            <b>即将执行的任务</b>
            <span>全部任务 · 24 小时内最多 8 项</span>
          </div>
          <div className="panel-body">
            {upcoming.length === 0 ? (
              <div className="tl-empty">24 小时内没有排定的触发。</div>
            ) : (
              <div className="upcoming">
                {upcoming.map((u) => (
                  <button className="up-item" key={u.id} onClick={() => setDetail(u.id)}>
                    <span className="t">{u.day} {u.t}</span>
                    <span className="n">{u.name}</span>
                    <span className="tag">{u.tag}</span>
                  </button>
                ))}
              </div>
            )}
          </div>
        </div>

        <div className="panel">
          <div className="panel-head">
            <b>调度概览</b>
            <span>全部任务</span>
          </div>
          <div className="panel-body">
            <div className="run-row">
              <span className="st" style={{ background: 'var(--green)' }} />
              <span className="r-txt">
                <b>已启用</b>
                <span>由运行中的网关按计划触发</span>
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
                <b>需关注</b>
                <span>{failed.length ? failed.map((f) => f.name).join('、') : '没有失败记录'}</span>
              </span>
              <span className="r-time">{failed.length}</span>
            </div>
          </div>
        </div>
      </div>

      {(creating || editing) && <CronEditor job={editing} onClose={() => {setCreating(false); setEditing(undefined);}} />}
      {inboxOpen && <Modal title="提醒收件箱" sub="当前智能体 · 最近 100 条" width={560} onClose={() => setInboxOpen(false)} footer={<>
        <button className="btn ghost" disabled={!unread.length || app.pending['cron:read']}
          onClick={() => void store.readCronReminders(unread.map(item => item.id))}>全部已读</button>
        <span className="spacer"/><button className="btn" onClick={() => setInboxOpen(false)}>关闭</button>
      </>}>
        {app.cronInboxError && <LoadError message={app.cronInboxError} onRetry={() => void store.refreshCronInbox()}/>}
        {!app.cronInboxError && !app.cronInbox.length && <div className="tl-empty">{app.cronInboxRevision === undefined ? '正在读取提醒…' : '还没有收到提醒'}</div>}
        {app.cronInbox.map(item => <article className="cron-reminder" key={item.id}>
          <header><b>{item.name}</b><time>{new Date(item.createdAtMs).toLocaleString('zh-CN')}</time>
            {item.unread && <button disabled={app.pending['cron:read']} onClick={() => void store.readCronReminders([item.id])}>标为已读</button>}
          </header>
          <p>{item.message}</p>
        </article>)}
      </Modal>}
      {detail && (
        <CronDetail
          job={detail}
          onClose={() => setDetail(null)}
        />
      )}
    </section>
  );
}

function PolicyEditor({policy, change}: {policy:CronPolicy; change:(value:CronPolicy) => void}) {
  const minutes = [1,3,5,10,15,30,60];
  return <details className="cron-policy" onToggle={event => {
    if (event.currentTarget.open) event.currentTarget.scrollIntoView({block:'nearest'});
  }}>
    <summary>高级设置 · 超时与重试</summary>
    <div className="field"><label>执行超时</label>
      <Dropdown variant="standard" label="执行超时" value={String(policy.timeoutMinutes)} choose={value => change({...policy,timeoutMinutes:Number(value)})}
        items={minutes.map(value => ({value:String(value),label:`${value} 分钟`}))} />
    </div>
    <div className="field"><label>失败重试</label>
      <Dropdown variant="standard" label="失败重试" value={String(policy.maxRetries)} choose={value => change({...policy,maxRetries:Number(value)})}
        items={[0,1,2,3,4,5].map(count => ({value:String(count),label:count ? `最多重试 ${count} 次` : '不重试'}))} />
    </div>
    {policy.maxRetries > 0 && <div className="field"><label>重试间隔</label>
      <Dropdown variant="standard" label="重试间隔" value={String(policy.fixedDelayMinutes ?? 0)} choose={value => change({...policy,fixedDelayMinutes:Number(value) || undefined})}
        items={[{value:'0',label:'指数退避'}, ...[...new Set([...minutes,policy.fixedDelayMinutes ?? 1])].map(value => ({value:String(value),label:`固定 ${value} 分钟`}))]} />
    </div>}
    <span className="hint">{policyText(policy)}。周期任务在等待期后的计划时间执行。结果未知时暂停，核实后才能恢复。</span>
  </details>;
}

function CronEditor({ job, onClose }: { job?: CronRow; onClose: () => void }) {
  const app = useApp();
  const [kind, setKind] = useState<'reminder' | 'agent' | 'script'>('reminder');
  const [skillName, setSkillName] = useState('');
  const [skills, setSkills] = useState<string[]>();
  const [skillError, setSkillError] = useState('');
  const [retry, setRetry] = useState(0);
  const reminder = (job?.payloadKind ?? kind) === 'reminder';
  const [changedPolicy, setPolicy] = useState<CronPolicy>();
  useEffect(() => {
    if (kind !== 'script' || job) return;
    const controller = new AbortController();
    setSkillError('');
    setSkills(undefined);
    setSkillName('');
    void API.cronSkills(app.agentId, controller.signal).then(result => {
      if (controller.signal.aborted) return;
      if (result.error || !Array.isArray(result.skills)) throw new Error(result.error || '技能列表不可用');
      setSkills(result.skills.filter(skill => skill.enabled && skill.available !== false).map(skill => skill.name));
    }).catch(error => { if (!controller.signal.aborted) setSkillError(String(error)); });
    return () => controller.abort();
  }, [app.agentId, kind, job, retry]);
  const [name, setName] = useState(job?.name ?? '');
  const [message, setMessage] = useState(job?.message ?? '');
  const [mode, setMode] = useState(job ? 'keep' : 'daily');
  const [time, setTime] = useState(() => describeSchedule(job?.expr ?? '').match(/\d\d:\d\d$/)?.[0] ?? '09:00');
  const [days, setDays] = useState(() => {
    const selected = job?.schedule?.expr?.split(' ').at(-1)?.split(',').filter(day => Object.hasOwn(weekdays, day));
    return selected?.length ? selected : ['MON'];
  });
  const [date, setDate] = useState(() => localDateTime(job?.schedule?.atMs ?? Date.now() + 3600000));
  const [expr, setExpr] = useState(job?.schedule?.expr ?? '0 0 9 * * MON-FRI');
  const [minutes, setMinutes] = useState(String((job?.schedule?.everyMs ?? 1800000) / 60000));
  const [phrase, setPhrase] = useState('');
  const [quick, setQuick] = useState(false);
  const [invalidPhrase, setInvalidPhrase] = useState(false);
  function fillReminder() {
    const parsed = parseReminder(phrase);
    setInvalidPhrase(!parsed);
    if (!parsed) return;
    setName(Array.from(parsed.message).slice(0, 24).join(''));
    setMessage(parsed.message);
    setMode(parsed.mode);
    if (parsed.time) setTime(parsed.time);
    if (parsed.days.length) setDays(parsed.days);
    if (parsed.date) setDate(parsed.date);
    if (parsed.minutes) setMinutes(parsed.minutes);
    setQuick(false);
  }
  const busy = Boolean(app.pending[job ? `cron:edit:${job.id}` : 'cron:create']);
  const draft = {mode, time, days, date, minutes, expr};
  const validRule = cronSchedule(draft) !== null;
  const valid = name.trim() && message.trim() && validRule && (kind !== 'script' || skills?.includes(skillName));
  const zone = job?.timezone || '服务调度时区';

  async function submit(): Promise<void> {
    if (!valid || busy) return;
    const schedule = cronSchedule(draft);
    if (schedule === null) return store.toast('请重新选择未来的执行时间');
    const policy = reminder ? undefined : changedPolicy;
    const ok = job ? await store.editCron(job, {name:name.trim(), message, schedule, policy})
      : await store.createCron({kind, skillName, policy, name:name.trim(), message:message.trim(), cronExpr:schedule?.cron_expr,
        everySeconds:schedule?.every_seconds, atMs:schedule?.at_ms});
    if (ok) onClose();
  }

  return (
    <Modal
      title={job ? '编辑定时任务' : '新建定时任务'}
      sub={job ? `保留原任务类型、投递渠道和执行记录。${job.on ? '' : '保存后仍为暂停状态。'}`
        : reminder ? '到点后送至工作动态和提醒收件箱，不调用模型。' : '到点后自动执行，可能调用模型和工具。最终回复保存在本机执行记录中。'}
      onClose={onClose}
      width={480}
      footer={
        <>
          <span className="spacer" />
          <button className="btn" onClick={onClose}>
            取消
          </button>
          <button className="btn primary" onClick={() => void submit()} disabled={!valid || busy}>
            {job ? busy ? '保存中…' : '保存修改' : busy ? '创建中…' : '创建'}
          </button>
        </>
      }
    >
      {!job && <div className="field">
        <label>任务类型</label>
        <div className="seg" role="group" aria-label="任务类型">
          {(['reminder','agent','script'] as const).map(value => <button key={value} className={kind === value ? 'on' : ''}
            aria-pressed={kind === value} onClick={() => setKind(value)}>{value === 'reminder' ? '提醒' : value === 'agent' ? 'AI 任务' : '技能任务'}</button>)}
        </div>
      </div>}
      {!job && reminder && <div className="field cron-quick">
        <button className="btn ghost" aria-expanded={quick} onClick={() => setQuick(!quick)}>{quick ? '收起一句话填写' : '一句话填写'}</button>
        {quick && <>
          <div className="cron-phrase">
            <input aria-label="一句话提醒" placeholder="每天上午9点提醒我喝水" value={phrase}
              onChange={event => { setPhrase(event.target.value); setInvalidPhrase(false); }}
              onKeyDown={event => { if (event.key === 'Enter' && !event.nativeEvent.isComposing && !busy) { event.preventDefault(); fillReminder(); } }} />
            <button className="btn" disabled={!phrase.trim() || busy} onClick={fillReminder}>填入表单</button>
          </div>
          <span className="hint">本机解析，替换下方草稿，不会自动创建。也可输入「明天 14:30 提醒我开会」「每隔 30 分钟提醒我休息」。</span>
          {invalidPhrase && <span role="alert">请用明确的未来时间或重复规则 + 提醒我 + 内容，例如「每周一、三下午3点提醒我复盘」。</span>}
        </>}
      </div>}
      {kind === 'script' && <div className="field">
        <label>执行技能</label>
        {skillError ? <LoadError message={skillError} onRetry={() => setRetry(retry + 1)} />
          : !skills ? <Busy label="读取可用技能" /> : skills.length === 0 ? <span className="hint">当前智能体没有可用技能，请先在技能与工具中启用。</span>
          : <Dropdown variant="standard" label="执行技能" searchable placeholder="选择已启用的技能" value={skillName} choose={setSkillName}
              items={skills.map(name => ({value:name, label:name}))} />}
      </div>}
      <div className="field">
        <label>名称</label>
        <input value={name} placeholder="例如：晨会提醒" onChange={(e) => setName(e.target.value)} />
      </div>
      <div className="field">
        <label>{reminder ? '提醒内容' : '任务指令'}</label>
        <textarea
          rows={3}
          value={message}
          placeholder={reminder ? '例如：准备今天的晨会资料' : '例如：汇总昨天的工作记录，并列出待办事项'}
          onChange={(e) => setMessage(e.target.value)}
        />
      </div>
      <div className="field">
        <label>触发方式</label>
        <Dropdown variant="standard" label="触发方式" value={mode} choose={setMode} items={[
          ...(job ? [{value:'keep', label:'保持原规则'}] : []),
          { value: 'once', label: '仅一次' }, { value: 'weekly', label: '每周' },
          { value: 'daily', label: '每天' }, { value: 'weekdays', label: '周一至周五' },
          { value: 'every', label: '固定间隔' }, { value: 'cron', label: '高级 · Cron 表达式' },
        ]} />
      </div>
      {job && mode === 'keep' ? <span className="hint">当前规则：{describeSchedule(job.expr)}</span>
      : mode === 'once' ? <div className="field">
        <label>执行时间（本机时区）</label>
        <input aria-label="执行时间" type="datetime-local" value={date} onChange={event => setDate(event.target.value)} />
        <span className="hint">{validRule ? '仅执行一次，不会重复。' : '请选择未来的有效时间。'}</span>
      </div> : mode === 'cron' ? (
        <div className="field">
          <label>Cron 表达式（6 段：秒 分 时 日 月 周）</label>
          <input value={expr} onChange={(e) => setExpr(e.target.value)} />
          <span className="hint">{validRule ? `按${zone}执行，具体规则由服务校验。` : '请填写六段，例如 0 0 9 * * MON-FRI（周一至周五 09:00）'}</span>
        </div>
      ) : mode === 'every' ? (
        <div className="field">
          <label>间隔（分钟）</label>
          <input
            value={minutes}
            inputMode="numeric"
            onChange={event => setMinutes(event.target.value)}
          />
          <span className="hint">{validRule ? `每 ${Number(minutes)} 分钟执行，首次在一个间隔后。` : '请输入 1 至 525600 的整数。'}</span>
        </div>
      ) : (
        <div className="field">
          {mode === 'weekly' && <div className="cron-days" role="group" aria-label="选择星期">
            {Object.entries(weekdays).map(([day, label]) => <button key={day} aria-pressed={days.includes(day)}
              onClick={() => setDays(days.includes(day) ? days.filter(value => value !== day) : [...days, day])}>{label}</button>)}
          </div>}
          <label>{reminder ? '提醒时间' : '执行时间'}</label>
          <input type="time" aria-label={reminder ? '提醒时间' : '执行时间'} value={time} onChange={event => setTime(event.target.value)} />
          <span className="hint">{!time ? '请选择时间' : mode === 'weekly' && !days.length ? '请至少选择一天' : `按${zone}执行。`}</span>
        </div>
      )}
      {!reminder && <PolicyEditor policy={changedPolicy ?? job?.policy ?? defaultPolicy} change={setPolicy} />}
      {job?.on && mode === 'keep' && changedPolicy && (job.failures ?? 0) > changedPolicy.maxRetries &&
        <span className="hint" role="status">当前连续失败次数已超过新上限，保存后将暂停任务，不再执行已排定的重试。</span>}
      {job?.deleteAfterRun && <span className="hint">此任务设置了成功后删除，修改规则不会取消该设置。</span>}
    </Modal>
  );
}

function RunOutput({agent, jobId, runId}: {agent:string; jobId:string; runId:string}) {
  const [open, setOpen] = useState(false);
  const [expanded, setExpanded] = useState(false);
  const [attempt, setAttempt] = useState(0);
  const [output, setOutput] = useState('');
  const [error, setError] = useState('');
  useEffect(() => {
    if (!open || output) return;
    const controller = new AbortController();
    setError('');
    void API.cronOutput(agent, jobId, runId, controller.signal).then(result => {
      if (controller.signal.aborted) return;
      if (!result.output) throw new Error(result.error || '无可用结果');
      setOutput(result.output);
    }).catch(reason => { if (!controller.signal.aborted) setError(String(reason)); });
    return () => controller.abort();
  }, [open, output, agent, jobId, runId, attempt]);
  return <div className="cron-output">
    <button aria-expanded={open} onClick={() => setOpen(!open)}>{open ? '收起结果' : '查看结果'}</button>
    {open && (output ? <>
      <button onClick={() => void copyText(output, '执行结果')}>复制结果</button>
      <button aria-pressed={expanded} onClick={() => setExpanded(!expanded)}>{expanded ? '限制高度' : '展开全文'}</button>
      <p className={expanded ? 'expanded' : ''}>{output}</p>
    </> : error ? <LoadError message={error} onRetry={() => setAttempt(attempt + 1)} /> : <Busy label="正在读取结果" />)}
  </div>;
}

function CronDetail({ job, onClose }: { job: CronRow; onClose: () => void }) {
  const app = useApp();
  const toggling = app.pending[`cron:toggle:${job.id}`];
  const deleting = app.pending[`cron:delete:${job.id}`];
  const failed = matchesCronStatus(job,'attention');
  const policy = job.policy ?? defaultPolicy;
  const lastLabel = job.requiresReview ? '待核实' : runLabels[job.lastStatus as keyof typeof runLabels];

  const rows: [string, React.ReactNode][] = [
    ['状态', executionState(job) || (job.on ? '已启用' : '已暂停')],
    ['执行超时', `${policy.timeoutMinutes} 分钟`],
    ['失败重试', policyText(policy)],
    ['触发规则', <span className="mono">{job.expr}</span>],
    ['任务类型', job.payloadKind === 'reminder' ? '提醒' : job.payloadKind === 'script' ? '技能' : job.payloadKind === 'agent' ? '智能体' : '—'],
    ['调度时区', job.timezone || '服务默认时区'],
    ['下次触发', job.next],
    ['倒计时', job.on ? job.nextIn : '已暂停'],
    [
      '上次触发',
      <span style={{ color: failed ? 'var(--red)' : undefined }}>
        {job.last}
        {lastLabel ? `（${lastLabel}）` : ''}
      </span>,
    ],
    ['任务 ID', <span className="mono">{job.id}</span>],
  ];
  if (job.lastError) rows.push(['失败原因', job.lastError]);
  if (job.skillName) rows.push(['执行技能', job.skillName]);
  if (job.failures) rows.push(['连续失败', `${job.failures} 次 · 连续 ${policy.maxRetries + 1} 次失败后自动暂停`]);

  return (
    <Modal
      title={job.name}
      sub="定时任务详情"
      width={640}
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
          {!job.requiresReview && (job.on || !job.failures) && <button className="btn" disabled={toggling || job.cancelling} onClick={() => void store.toggleCron(job.id, !job.on)}>
            {job.on ? '暂停' : '启用'}
          </button>}
          <CronAction job={job} primary />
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
      <div className="field">
        <label>执行记录 · 最近 10 次</label>
        {job.historyError && <span className="hint">执行记录读取失败：{job.historyError}</span>}
        {!job.historyError && !job.runs?.length && <span className="hint">暂无执行记录</span>}
        {groupRuns(job.runs ?? []).map(([day, runs]) => <section className="cron-day" key={day}>
          <strong>{day}</strong>
          {runs.map(run => <article className={`cron-reminder ${run.status}`} key={`${app.agentId}:${job.id}:${run.id}`}>
          <header>
            <b>{run.manual ? '手动' : run.retryNumber ? `第 ${run.retryNumber} 次重试` : '自动'}</b>
            <span style={{color:run.status === 'ok' ? 'var(--green)' : run.status === 'cancelled' ? 'var(--fg-3)' : 'var(--red)'}}>{runLabels[run.status]}</span>
            <span>{run.durationMs < 1000 ? `${run.durationMs} ms` : `${(run.durationMs / 1000).toFixed(1)} 秒`}</span>
            <time>{new Date(run.startedAtMs).toLocaleTimeString('zh-CN', {hour12:false})}</time>
          </header>
          {!run.manual && run.scheduledAtMs && run.startedAtMs - run.scheduledAtMs >= 60000 &&
            <p>延迟执行 · 原定 {new Date(run.scheduledAtMs).toLocaleString('zh-CN')}</p>}
          {run.error && <p>{run.error}</p>}
          {run.nextRetryAtMs && <p>当时安排重试：{new Date(run.nextRetryAtMs).toLocaleString('zh-CN')}</p>}
          {run.hasOutput && <RunOutput agent={app.agentId} jobId={job.id} runId={run.id} />}
          </article>)}
        </section>)}
      </div>
      <span className="hint">手动运行不改变原定时间。记录按本机时区显示。</span>
    </Modal>
  );
}
