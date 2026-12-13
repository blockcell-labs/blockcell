import { useEffect, useMemo } from 'react';
import { RunElapsed } from '../components/run-elapsed';
import { Icon } from '../components/icons';
import { store, useApp } from '../lib/store';
import { dirOf } from '../lib/format';
import { taskBelongsTo } from '../lib/history';

export function Inspector() {
  const app = useApp();
  const messages = app.messages[app.activeId] ?? [];
  let position = messages.length - 1;
  while (position >= 0 && messages[position].role !== 'assistant') position--;
  const last = messages[position];
  const tools = last?.tools ?? [];
  const changes = useMemo(() => app.inspTab === 'run' ? [] : messages.flatMap(message =>
    message.tools?.flatMap(tool => tool.changes ?? []) ?? []), [messages, app.inspTab]);
  const session = app.sessions.find(item => item.id === app.activeId);
  const tasks = session ? app.tasks.filter(task => !task.terminal && taskBelongsTo(task, session)) : [];
  const artifacts = useMemo(() => app.inspTab === 'out' ? messages.flatMap(message => message.artifact ?? []) : [],
    [messages, app.inspTab]);
  const waiting = last?.approval && !last.approval.resolution;

  // 上下文面板要显示技能/记忆，这两个数据源平时只有对应页面才加载，进这一页时按需补一次
  useEffect(() => {
    if (app.inspTab !== 'ctx' || !app.live) return;
    store.ensureLoaded('skills');
    store.ensureLoaded('memory');
  }, [app.inspTab, app.live, app.agentId]);

  const { chars, mine } = useMemo(() => {
    let chars = 0;
    let mine = 0;
    if (app.inspTab === 'ctx') for (const message of messages) {
      chars += message.text.length;
      if (message.role === 'user') mine++;
    }
    return { chars, mine };
  }, [messages, app.inspTab]);
  const enabledSkills = app.inspTab === 'ctx' ? app.skills.filter(skill => skill.status === 'on').length : 0;
  const memoryTotal = app.memoryStats?.total_active;

  return (
    <aside className="insp" aria-label="检查器">
      <div className="insp-head">
        {(
          [
            ['run', '运行'],
            ['ctx', '上下文'],
            ['out', '产出'],
          ] as const
        ).map(([id, label]) => (
          <button
            key={id}
            className={`insp-tab${app.inspTab === id ? ' on' : ''}`}
            onClick={() => store.setInspTab(id)}
          >
            {label}
          </button>
        ))}
        <span className="spacer" />
        <button className="icon-btn" title="收起检查器 ⌘I" onClick={() => store.setInspector(false)}>
          <Icon name="i-x" />
        </button>
      </div>

      <div className="insp-body">
        {app.inspTab === 'run' && (
          <>
            <div className="insp-sec">
              <h4>运行时间线</h4>
              <div className="timeline">
                {last?.plan?.length ? (
                  <div className="tl-item ok">
                    <div className="tl-top">
                      <b>plan</b>
                    </div>
                    <div className="tl-desc">拆成 {last.plan.length} 步</div>
                  </div>
                ) : null}
                {tools.map((t) => (
                  <div
                    key={t.id}
                    className={`tl-item ${t.status === 'ok' ? 'ok' : t.status === 'run' ? 'run' : 'wait'}`}
                  >
                    <div className="tl-top">
                      <b>{t.name}</b>
                      <span className="ms">{t.duration ?? '—'}</span>
                    </div>
                    <div className="tl-desc">
                      {t.summary}{t.args && <> · <em>{t.args}</em></>}
                    </div>
                  </div>
                ))}
                {waiting && (
                  <div className="tl-item wait">
                    <div className="tl-top">
                      <b>confirm</b>
                      <span className="ms">等待</span>
                    </div>
                    <div className="tl-desc">等待你对 {last?.approval?.tool} 的授权</div>
                  </div>
                )}
                {tasks.map(task => <div key={task.id} className="tl-item run">
                  <div className="tl-top"><b>{task.title}</b><span className="ms">{task.progress === null ? task.stateLabel : `${task.progress}%`}</span></div>
                  <div className="tl-desc">{task.stage || task.foot[1]}{task.totalTools !== undefined && ` · ${task.totalTools} 次工具调用`}</div>
                </div>)}
                {!last?.plan?.length && tools.length === 0 && !waiting && !tasks.length && (
                  <div className="tl-empty">
                    还没有工具调用。任务跑起来后，每一步都会出现在这里。
                  </div>
                )}
              </div>
            </div>

            <div className="insp-sec">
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
            </div>
          </>
        )}

        {app.inspTab === 'ctx' && (
          <>
            {/*
              网关不返回 token 计数（/v1/stats 里没有这一项），所以这里只摆算得出来的东西：
              消息条数与字符数是本地就能数的，token 用量明确标成「粗估」，
              不写 4.2K / 200K 这种看起来精确、实际是编的数字。
            */}
            <div className="insp-sec">
              <h4>这一轮对话</h4>
              <div className="ctx-card">
                <div className="ctx-row">
                  <span>消息</span>
                  <b>
                    {messages.length} 条 · 我 {mine} / 助手 {messages.length - mine}
                  </b>
                </div>
                <div className="ctx-row">
                  <span>字符</span>
                  <b>{chars.toLocaleString('en-US')}</b>
                </div>
                <div className="ctx-row">
                  <span>token 粗估</span>
                  <b>≈ {Math.round(chars / 4).toLocaleString('en-US')}</b>
                </div>
                <div className="ctx-row">
                  <span>工具调用</span>
                  <b>{tools.length} 次</b>
                </div>
              </div>
              <p className="insp-note">
                token 按 4 字符 ≈ 1 token 粗估，只是量级参考；网关没有真实的用量接口。
              </p>
            </div>

            <div className="insp-sec">
              <h4>已加载</h4>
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
                  <span>会话文件变更</span>
                  <b>{changes.length} 项</b>
                </div>
              </div>
            </div>
          </>
        )}

        {app.inspTab === 'out' && (
          <div className="insp-sec">
            <h4>会话文件变更</h4>
            {changes.map((change, index) => <div className="artifact" key={index}>
              <span className="tag">{change.action}</span>
              <div className="f-txt"><b title={change.path}>{change.path}</b></div>
            </div>)}
            {!artifacts.length && !changes.length && <div className="insp-empty">还没有收到文件变更回执。</div>}
            {artifacts.map((a) => (
              <div className="artifact" key={a.name} style={{ marginTop: 8 }}>
                <span className="f-ico">
                  <Icon name="i-sheet" />
                </span>
                <div className="f-txt">
                  <b>{a.name}</b>
                  <span>{a.meta}</span>
                </div>
                <button
                  className="icon-btn"
                  title={a.path ? '在文件页打开所在目录' : '这条产出没有记录路径'}
                  disabled={!a.path}
                  onClick={() => {
                    if (!a.path) return;
                    store.setView('files');
                    void store.openDir(dirOf(a.path));
                  }}
                >
                  <Icon name="i-folder" />
                </button>
              </div>
            ))}
          </div>
        )}
      </div>
    </aside>
  );
}
