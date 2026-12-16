import { Icon, type IconName } from '../components/icons';
import { store, useApp } from '../lib/store';
import { RECENT_FILES, SCENARIOS } from '../lib/fixtures';
import { effectiveModel, providerNames } from '../lib/config';
import { relativeTime } from '../lib/format';
import { useMemo } from 'react';

const SCENARIO_PROMPT: Record<string, string> = {
  s1: '把 ~/Downloads 里的订单 CSV 合并去重，输出一份汇总表。',
  s2: '监控 TSLA，跌破 200 提醒我，工作日盘中每 5 分钟看一次。',
  s3: '整理 Q4 财务报表，出一份对比 PDF。',
  s4: '每天 8:45 生成盘前摘要，写到 outputs/。',
};

export function EmptyView({ onTemplate }: { onTemplate: (text: string) => void }) {
  const app = useApp();
  const project = store.output.project;
  const history = useMemo(() => project ? store.projectSessions().slice(0, 6) : [], [project, app.sessions, app.agentId]);
  const primary = effectiveModel(app.config);
  const providers = providerNames(app.config);
  const setup = app.live && app.config && (!primary.model.trim() || !providers.length ||
    (primary.provider && !providers.includes(primary.provider)));
  // 连上真实网关后「最近文件」要用工作区里真实存在的东西，否则点了会报文件不存在
  const recent = app.live
    ? app.files.filter((f) => !f.isDir).slice(0, 3).map((f) => f.name)
    : RECENT_FILES;

  return (
    <section className="view empty-view">
      <div className="empty">
        <div className="empty-mark">
          <Icon name="i-cell" />
        </div>
        <h2>今天想让它做什么？</h2>
        {setup ? <>
          <p>首次使用？选择供应商和模型，测试连接后保存，重启网关使配置生效。</p>
          <button className="btn primary" onClick={() => { store.setView('settings'); store.setFilter('settings', 'model'); }}>配置模型</button>
        </> : <p>说一句话就行。工具调用按当前会话权限和安全策略执行。</p>}

        {project ? <section className="project-recent" aria-label="最近项目会话">
          <h3>最近会话 <span title={project.info.name}>{project.info.name}</span></h3>
          {history.length ? history.map(session => (
            <button key={session.id} onClick={() => store.selectSession(session.id)} title={session.title}>
              <Icon name="i-chat" />
              <span>{session.title}</span>
              <small>{session.state === 'run' ? '运行中' : session.state === 'wait' ? '等待审批' : session.updatedAt ? relativeTime(session.updatedAt) : session.time}</small>
            </button>
          )) : <p>{app.loads.sessions.loading ? '正在读取会话…' : '暂无项目会话'}</p>}
        </section> : <div className="scen-grid">
          {SCENARIOS.map((s) => (
            <button key={s.id} className="scen" title="填入输入框，编辑后发送" onClick={() => onTemplate(SCENARIO_PROMPT[s.id] ?? s.title)}>
              <span className="s-ico">
                <Icon name={s.icon as IconName} />
              </span>
              <span>
                <b>{s.title}</b>
                <span>{s.desc}</span>
              </span>
            </button>
          ))}
        </div>}

        {!project && recent.length > 0 && (
          <div className="recent">
            <span>最近文件</span>
            {recent.map((name) => (
              <button key={name} className="tag" title="填入输入框，编辑后发送" onClick={() => onTemplate(`读一下 ${name}，先给我结论。`)}>
                {name}
              </button>
            ))}
          </div>
        )}

        {app.live && !app.health && (
          <p style={{ fontSize: 11, color: 'var(--fg-4)', marginTop: 10 }}>
            网关还没连上，发送会失败。检查状态栏或重新启动网关。
          </p>
        )}
      </div>
    </section>
  );
}
