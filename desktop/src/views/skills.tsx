import { PageActions, RefreshAction } from '../components/page-actions';
import { ContextTarget } from '../components/context-menu';
import { copyText } from '../lib/clipboard';
import { useState } from 'react';
import { skillIssue, skillState, type Directory } from '../lib/mcp';
import { Icon, type IconName } from '../components/icons';
import { Busy, Empty, LoadError, Modal, Skeleton } from '../components/ui';
import { API } from '../lib/api';
import { store, useApp } from '../lib/store';
import type { SkillCard } from '../lib/fixtures';

const STATUS: Record<string, { label: string; cls: string }> = {
  on: { label: '已启用', cls: 'run' },
  update: { label: '可更新', cls: 'blue' },
  config: { label: '已停用 · 有依赖', cls: 'wait' },
  off: { label: '已停用', cls: 'idle' },
};

export function SkillsView({ query, clear, status, directory, resolve }: {
  query: string; clear: () => void; status: string; directory?: Directory;
  resolve: (name: string, action: string) => void;
}) {
  const app = useApp();
  const cat = app.filters.skills ?? 'all';
  const [detail, setDetail] = useState<SkillCard | null>(null);
  const [hub, setHub] = useState(false);
  const [ext, setExt] = useState(false);

  const load = app.loads.skills;
  const firstLoad = app.live && load.loading && app.skills.length === 0;
  const q = query.trim().toLowerCase();

  const list = app.skills.filter((s) => {
    if (cat !== 'all' && s.cat !== cat) return false;
    if (status !== 'all' && status !== skillState(s, directory, app.agentId)) return false;
    if (!q) return true;
    return (
      s.name.toLowerCase().includes(q) ||
      s.rawName?.toLowerCase().includes(q) ||
      s.desc.toLowerCase().includes(q) ||
      s.tags.some((t) => t.toLowerCase().includes(q))
    );
  });

  return (
    <section className="view">
        <PageActions>
          {load.loading && app.skills.length > 0 && <Busy label="刷新中" />}
          <RefreshAction loading={load.loading} refresh={() => store.refresh('skills')} />
          <button className="btn" onClick={() => setExt(true)} title="从 zip 包或 SKILL.md 链接安装">
            <Icon name="i-ext" style={{ width: 12, height: 12, verticalAlign: -2 }} /> 从 URL 安装
          </button>
          <button className="btn primary" onClick={() => setHub(true)}>
            <Icon name="i-plus" style={{ width: 12, height: 12, verticalAlign: -2 }} /> 安装技能
          </button>
        </PageActions>

      {app.live && load.error && (
        <LoadError
          message={`技能列表没取到：${load.error}`}
          retrying={load.loading}
          onRetry={() => store.refresh('skills')}
        />
      )}

      {firstLoad ? (
        <div className="skill-grid">
          <Skeleton rows={1} height={168} />
          <Skeleton rows={1} height={168} />
          <Skeleton rows={1} height={168} />
        </div>
      ) : (
        <div className="skill-grid">
          {list.map((skill) => {
            const status = STATUS[skill.status] ?? STATUS.off;
            const on = skill.status === 'on';
            const issue = skillIssue(skill, directory, app.agentId);
            const tools = [...(skill.mcpTools ?? []), ...(skill.mcpChoices ?? [])];
            const toggling = app.pending[`skill:toggle:${skill.rawName}`];
            const disabled = !skill.rawName || toggling || (!on && Boolean(issue));
            const toggle = () => { if (skill.rawName) void store.toggleSkill(skill.rawName, !on); };
            return (
              <ContextTarget key={skill.id} label="技能操作" items={[
                ['查看详情', () => setDetail(skill)],
                ['复制名称', () => void copyText(skill.rawName || skill.name, '技能名称')],
                !!issue && [issue.label, () => resolve(issue.name, issue.action)],
                [on ? '停用' : '启用', toggle, disabled],
              ]}><article className={`skill${on || issue ? '' : ' dim'}`}>
                <div className="skill-top">
                  <span className="s-ico">
                    <Icon name={skill.icon as IconName} />
                  </span>
                  <span className="s-name">
                    <b>{skill.name}</b>
                    <span>{skill.ver}</span>
                  </span>
                  <span className={`pill ${issue || skill.unavailable ? 'wait' : status.cls}`} style={{ height: 17, fontSize: 9 }}>
                    {issue || skill.unavailable ? '待配置' : status.label}
                  </span>
                </div>
                <p>{skill.desc}</p>
                <div className="s-tags">
                  {skill.tags.length === 0 && <span className="tag">无触发词</span>}
                  {skill.tags.slice(0, 3).map((tag) => (
                    <span className="tag" key={tag} title={tag}>
                      {tag}
                    </span>
                  ))}
                </div>
                <div className="skill-foot">
                  <button
                    className={`switch${on ? ' on' : ''}`}
                    aria-label={on ? '停用' : '启用'}
                    aria-pressed={on}
                    disabled={disabled}
                    onClick={toggle}
                  />
                  <span className="spacer" />
                  {issue && <button className="btn mcp-dependency" onClick={() => resolve(issue.name, issue.action)}>{issue.label} →</button>}
                  {!issue && tools.length ? <button className="btn ghost" title={tools.join('、')}
                    onClick={() => resolve(tools[0].split('__')[0], 'inspect')}>MCP 服务 →</button> : null}
                  {!issue && (skill.status === 'config' || skill.unavailable) && (
                    <button className="btn primary" onClick={() => setDetail(skill)}>
                      查看依赖
                    </button>
                  )}
                  <button className="btn ghost" onClick={() => setDetail(skill)}>
                    详情
                  </button>
                </div>
              </article></ContextTarget>
            );
          })}
        </div>
      )}

      {!firstLoad && list.length === 0 && (
        <Empty
          icon="i-skill"
          title={app.skills.length === 0 ? '还没有技能' : '没有匹配的技能'}
          hint={
            app.skills.length === 0
              ? '技能放在 ~/.blockcell/skills 或工作区 .blockcell/skills 下；也可以从社区中心安装。'
              : '换个关键词，或点「全部」看所有技能。'
          }
          action={
            app.skills.length ? <button className="btn" onClick={clear}>重置筛选</button> :
            <button className="btn" onClick={() => setHub(true)}>
              从社区中心安装
            </button>
          }
        />
      )}

      {!firstLoad && list.length > 0 && (
        <div className="more-bar">
          <span>
            已显示 {list.length} 个 · 共 {app.skills.length} 个技能
            {app.live ? '' : '（演示数据）'}
          </span>
        </div>
      )}

      {detail && <SkillDetail skill={detail} issue={skillIssue(detail, directory, app.agentId)?.label} onClose={() => setDetail(null)} />}
      {hub && <HubModal onClose={() => setHub(false)} />}
      {ext && <ExternalInstallModal onClose={() => setExt(false)} />}
    </section>
  );
}

/**
 * 从 URL 装外部技能。
 * 网关接受 zip 包或单个 SKILL.md 链接，会先做 SSRF 校验再下载；
 * 失败是 200 + `{status:"error", message}`，所以提示语要用 message 而不是 HTTP 状态。
 */
function ExternalInstallModal({ onClose }: { onClose: () => void }) {
  const app = useApp();
  const [url, setUrl] = useState('');
  const [error, setError] = useState<string | null>(null);
  const busy = Boolean(app.pending['skill:install-external']);
  const valid = /^https?:\/\/\S+$/i.test(url.trim());

  async function install(): Promise<void> {
    setError(null);
    const ok = await store.installSkillExternal(url.trim());
    if (ok) onClose();
    else setError('网关没有装成功，原因见右下角提示（也会显示在技能列表的刷新结果里）。');
  }

  return (
    <Modal
      title="从 URL 安装技能"
      sub="POST /v1/skills/install-external"
      onClose={onClose}
      width={520}
      footer={
        <>
          <span className="spacer" />
          <button className="btn" onClick={onClose}>
            取消
          </button>
          <button
            className="btn primary"
            disabled={!valid || busy || !app.live}
            onClick={() => void install()}
          >
            {busy ? '下载并安装…' : '安装'}
          </button>
        </>
      }
    >
      <div className="field">
        <label>技能地址</label>
        <input
          value={url}
          spellCheck={false}
          placeholder="https://example.com/my-skill.zip"
          onChange={(e) => setUrl(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === 'Enter' && valid && !busy) {
              e.preventDefault();
              void install();
            }
          }}
        />
        <span className="hint">
          支持 <code>.zip</code> 技能包（含 SKILL.md）或单个 <code>SKILL.md</code> 链接。
          网关会拒绝内网地址；装完的文件落在用户技能目录，需要时再在这里启用。
        </span>
      </div>
      {!app.live && (
        <div className="load-error" style={{ borderColor: 'var(--line-2)', background: 'var(--panel-2)' }}>
          <Icon name="i-shield" />
          <span className="le-txt">演示模式下不能装技能，先启动网关。</span>
        </div>
      )}
      {error && (
        <div className="load-error">
          <Icon name="i-shield" />
          <span className="le-txt">{error}</span>
        </div>
      )}
    </Modal>
  );
}

function SkillDetail({ skill, issue, onClose }: { skill: SkillCard; issue?: string; onClose: () => void }) {
  const on = skill.status === 'on';
  const removable = skill.source !== 'builtin';
  return (
    <Modal
      title={skill.name}
      sub={skill.ver}
      onClose={onClose}
      width={520}
      footer={
        <>
          <span className="spacer" />
          {removable && skill.rawName && (
            <button
              className="btn danger"
              onClick={() => {
                void store.deleteSkill(skill.rawName!);
                onClose();
              }}
            >
              删除技能
            </button>
          )}
          <button
            className="btn"
            disabled={!on && !!issue}
            onClick={() => { if (skill.rawName) void store.toggleSkill(skill.rawName, !on); onClose(); }}
          >
            {on ? '停用' : '启用'}
          </button>
          <button className="btn primary" onClick={onClose}>
            关闭
          </button>
        </>
      }
    >
      <div className="field">
        <label>说明</label>
        <p style={{ fontSize: 12, lineHeight: 1.7, color: 'var(--fg-2)' }}>{skill.desc}</p>
      </div>
      <div className="field-row">
        <div className="field">
          <label>来源</label>
          <span className="set-val" style={{ alignSelf: 'flex-start' }}>
            {skill.source || '未知'}
          </span>
        </div>
        <div className="field">
          <label>状态</label>
          <span className="set-val" style={{ alignSelf: 'flex-start' }}>
            {issue || skill.unavailable ? `待配置 · ${issue || skill.unavailable}` : STATUS[skill.status]?.label ?? skill.status}
          </span>
        </div>
      </div>
      <div className="field">
        <label>触发词</label>
        <div className="s-tags">
          {skill.tags.length === 0 && <span className="tag">无</span>}
          {skill.tags.map((tag) => (
            <span className="tag" key={tag}>
              {tag}
            </span>
          ))}
        </div>
      </div>
      {skill.requires && skill.requires.length > 0 && (
        <div className="field">
          <label>运行依赖</label>
          <div className="s-tags">
            {skill.requires.map((item) => (
              <span className="tag" key={item} style={{ color: 'var(--amber)' }}>
                {item}
              </span>
            ))}
          </div>
          <span className="hint">
            缺依赖时技能能启用但调用会失败。环境变量由启动网关的那个 shell 提供（写进启动脚本或
            config 的 env），可执行文件要装到 PATH —— 桌面端不会替你装东西。
          </span>
        </div>
      )}
    </Modal>
  );
}

interface HubSkill {
  name?: string;
  description?: string;
  version?: string;
  author?: string;
  downloads?: number;
}

function HubModal({ onClose }: { onClose: () => void }) {
  const [items, setItems] = useState<HubSkill[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  async function search(): Promise<void> {
    setBusy(true);
    setError(null);
    try {
      const res = (await API.hubSkills()) as { skills?: HubSkill[]; error?: string };
      setItems(res.skills ?? []);
      if (res.error) setError(res.error);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
      setItems([]);
    } finally {
      setBusy(false);
    }
  }

  return (
    <Modal
      title="社区技能中心"
      sub="从 communityHub 拉取热门技能"
      onClose={onClose}
      width={520}
      footer={
        <>
          <span className="spacer" />
          <button className="btn" onClick={() => void search()} disabled={busy}>
            {items === null ? '拉取列表' : '重新拉取'}
          </button>
          <button className="btn primary" onClick={onClose}>
            关闭
          </button>
        </>
      }
    >
      {items === null && !error && (
        <p style={{ fontSize: 11.5, color: 'var(--fg-3)', lineHeight: 1.7 }}>
          点「拉取列表」从社区中心取热门技能。需要先在 config 里配置 <code>communityHub</code>{' '}
          的地址与 API key，否则网关会直接返回未配置。
        </p>
      )}
      {busy && <Busy label="正在拉取…" />}
      {error && (
        <div className="load-error" style={{ marginTop: 8 }}>
          <Icon name="i-shield" />
          <span className="le-txt">{error}</span>
        </div>
      )}
      {items && items.length === 0 && !error && (
        <p style={{ fontSize: 11.5, color: 'var(--fg-3)' }}>社区中心没有返回任何技能。</p>
      )}
      {items?.map((item, i) => {
        const name = item.name ?? `skill-${i}`;
        return (
          <div className="hub-row" key={name}>
            <span className="hub-txt">
              <b>{name}</b>
              <span>{item.description || '（无描述）'}</span>
            </span>
            {item.version && <span className="tag">{item.version}</span>}
            <button
              className="btn"
              disabled={Boolean(store.getSnapshot().pending[`skill:install:${name}`])}
              onClick={() => void store.installSkill(name)}
            >
              安装
            </button>
          </div>
        );
      })}
    </Modal>
  );
}
