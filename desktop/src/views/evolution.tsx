import { Dropdown } from '../components/Dropdown';
import { ContextTarget } from '../components/context-menu';
import { copyText } from '../lib/clipboard';
import { PageActions, RefreshAction } from '../components/page-actions';
import { useEffect, useState } from 'react';
import { Icon } from '../components/icons';
import { Busy, LoadError, Modal, Skeleton } from '../components/ui';
import { store, useApp } from '../lib/store';
import { relativeTime } from '../lib/format';
import type { ToolEvolutionRecord } from '../lib/api';
import type { Proposal } from '../lib/fixtures';

/**
 * 工具进化的状态来自 `CoreEvolutionStatus`（crates/skills/src/core_evolution.rs），
 * 和技能进化的 `EvolutionStatus` 不是一套枚举，别混用一张表。
 */
const TOOL_STATUS: Record<string, { label: string; pill: string }> = {
  Requested: { label: '已请求', pill: 'idle' },
  Generating: { label: '生成代码', pill: 'wait' },
  Generated: { label: '已生成', pill: 'wait' },
  Compiling: { label: '编译中', pill: 'wait' },
  Compiled: { label: '编译通过', pill: 'blue' },
  CompileFailed: { label: '编译失败', pill: 'rust' },
  Validating: { label: '验证中', pill: 'wait' },
  Validated: { label: '验证通过', pill: 'blue' },
  ValidationFailed: { label: '验证未通过', pill: 'rust' },
  Loading: { label: '加载中', pill: 'wait' },
  Active: { label: '已启用', pill: 'blue' },
  Failed: { label: '失败', pill: 'rust' },
  Blocked: { label: '已阻止', pill: 'rust' },
};

function toolStatus(status: string): { label: string; pill: string } {
  return TOOL_STATUS[status] ?? { label: status, pill: 'idle' };
}

export function EvolutionView() {
  const app = useApp();
  const [detail, setDetail] = useState<Proposal | null>(null);
  const [toolDetail, setToolDetail] = useState<ToolEvolutionRecord | null>(null);
  const [triggering, setTriggering] = useState(false);
  const load = app.loads.evolution;
  const firstLoad = app.live && load.loading && app.proposals.length === 0;
  const summary = app.evolutionSummary;
  const filter = app.filters.evolution ?? 'all';
  const tools = app.toolEvolutions.filter(record => store.matchesPageQuery(record.capability_id, record.description, record.id));
  const hasRecords = app.proposals.length + app.toolEvolutions.length > 0;
  const activeCount = app.proposals.filter((p) => p.active).length;
  const list = app.proposals.filter((p) => {
    if (!store.matchesPageQuery(p.title, p.desc, p.skillName, p.id)) return false;
    if (filter === 'all') return true;
    const status = (p.status ?? '').toLowerCase();
    if (filter === 'active') return Boolean(p.active);
    if (filter === 'completed') return status === 'completed';
    if (filter === 'failed') return status === 'failed' || status === 'rolledback';
    return true;
  });

  return (
    <section className="view">
      <div className="view-head split">
        <div className="seg">
          {[
            ['all', `全部 ${app.proposals.length}`],
            ['active', `进行中 ${activeCount}`],
            [
              'completed',
              `已完成 ${app.proposals.filter((p) => (p.status ?? '').toLowerCase() === 'completed').length}`,
            ],
            [
              'failed',
              `失败 ${app.proposals.filter((p) => ['failed', 'rolledback'].includes((p.status ?? '').toLowerCase())).length}`,
            ],
          ].map(([id, label]) => (
            <button
              key={id}
              className={filter === id ? 'on' : ''}
              onClick={() => store.setFilter('evolution', id)}
            >
              {label}
            </button>
          ))}
        </div>
        <PageActions>
          {load.loading && app.proposals.length > 0 && <Busy label="刷新中" />}
          <RefreshAction loading={load.loading} refresh={() => store.refresh('evolution')} />
          <button className="btn primary" onClick={() => setTriggering(true)}>
            <Icon name="i-dna" style={{ width: 12, height: 12, verticalAlign: -2 }} /> 触发一次进化
          </button>
        </PageActions>
      </div>

      {app.live && load.error && (
        <LoadError
          message={`进化记录没取到：${load.error}`}
          retrying={load.loading}
          onRetry={() => store.refresh('evolution')}
        />
      )}

      {summary && (
        <div className="grid-4">
          <div className="stat">
            <div className="s-label">技能存量</div>
            <div className="s-value">
              {summary.inventory.builtin_skills + summary.inventory.user_skills}
              <small>个</small>
            </div>
            <div className="s-delta up">
              <Icon name="i-up" />
              内置 {summary.inventory.builtin_skills} · 用户 {summary.inventory.user_skills}
            </div>
          </div>
          <div className="stat">
            <div className="s-label">注册工具</div>
            <div className="s-value">
              {summary.inventory.registered_tools}
              <small>个</small>
            </div>
            <div className="s-delta up">
              <Icon name="i-up" />
              可被编排调用
            </div>
          </div>
          <div className="stat">
            <div className="s-label">技能进化</div>
            <div className="s-value">
              {summary.skill_evolution.total}
              <small>条</small>
            </div>
            <div className={`s-delta ${summary.skill_evolution.failed > 0 ? 'down' : 'up'}`}>
              <Icon name={summary.skill_evolution.failed > 0 ? 'i-dn' : 'i-up'} />
              进行 {summary.skill_evolution.active} · 失败 {summary.skill_evolution.failed}
            </div>
          </div>
          <div className="stat">
            <div className="s-label">工具进化</div>
            <div className="s-value">
              {summary.tool_evolution.total}
              <small>条</small>
            </div>
            <div className={`s-delta ${summary.tool_evolution.failed > 0 ? 'down' : 'up'}`}>
              <Icon name={summary.tool_evolution.failed > 0 ? 'i-dn' : 'i-up'} />
              进行 {summary.tool_evolution.active} · 失败 {summary.tool_evolution.failed}
            </div>
          </div>
        </div>
      )}

      {firstLoad && (
        <div style={{ marginTop: 10 }}>
          <Skeleton rows={2} height={124} />
        </div>
      )}

      {list.map((p) => {
        const stopping = app.pending[`evo:stop:${p.id}`];
        const resuming = app.pending[`evo:resume:${p.id}`];
        const deleting = app.pending[`evo:delete:${p.id}`];
        return (
          <ContextTarget key={p.id} label="技能进化操作" items={[
            ['查看详情', () => setDetail(p)],
            ['复制内容', () => void copyText(`${p.title}\n${p.desc}`, '进化记录')],
            p.active ? ['停止', () => void store.stopEvolution(p.id), stopping, true]
              : ['恢复', () => void store.resumeEvolution(p.id), resuming],
          ]}><article className="evo">
            <div className="evo-top">
              <span className="e-ico">
                <Icon name="i-dna" />
              </span>
              <b>{p.title}</b>
              <span className={`pill ${p.active ? 'wait' : p.status === 'completed' ? 'blue' : 'idle'}`}>
                {p.statusLabel ?? '记录'}
              </span>
            </div>
            <p>{p.desc}</p>
            <div className="diff">
              <span className="add">审计 {p.add || '—'}</span>
              <span className="del">{p.del}</span>
              {p.skillName && <span style={{ color: 'var(--fg-3)' }}>· {p.skillName}</span>}
            </div>
            <div className="evo-foot">
              <span className="mono">{p.meta}</span>
              <button className="btn" onClick={() => setDetail(p)}>
                详情
              </button>
              {p.active ? (
                <button className="btn" onClick={() => void store.stopEvolution(p.id)} disabled={stopping}>
                  {stopping ? '停止中…' : '停止'}
                </button>
              ) : (
                <button className="btn" onClick={() => void store.resumeEvolution(p.id)} disabled={resuming}>
                  {resuming ? '恢复中…' : '恢复'}
                </button>
              )}
              <button
                className="btn ghost danger-text"
                onClick={() => void store.deleteEvolution(p.id)}
                disabled={deleting}
              >
                删除
              </button>
            </div>
          </article></ContextTarget>
        );
      })}

      {!firstLoad && list.length === 0 && tools.length === 0 && (
        <div className="blank">
          <span className="b-ico">
            <Icon name="i-dna" />
          </span>
          <b>{!hasRecords ? '还没有进化记录' : '没有符合条件的记录'}</b>
          <p>
            {!hasRecords
              ? '进化是网关在观察到重复失败后，自己改技能/工具的实现。默认由失败次数阈值触发，也可以在技能页针对单个技能手动触发。'
              : '请更换搜索词或重置筛选条件。'}
          </p>
          <button
            className="btn primary"
            onClick={() => {
              if (!hasRecords) return setTriggering(true);
              store.setPageQuery('');
              store.setFilter('evolution', 'all');
            }}
          >
            {!hasRecords ? '手动触发一次' : '看全部记录'}
          </button>
        </div>
      )}

      {!firstLoad && list.length === 0 && app.proposals.length > 0 && tools.length > 0 && (
        <div className="tl-empty" style={{ marginTop: 10 }}>
          技能进化在这个筛选下没有记录；下面列的是工具进化，不受这个筛选影响。
        </div>
      )}

      {/*
        工具进化单列一段：它改的是「工具实现」（网关生成的脚本），跟技能进化的记录结构、
        状态枚举、可做的动作都不一样。之前只统计不展示，统计卡说「1 条」而列表是空的。
      */}
      {tools.length > 0 && (
        <div className="evo-group">
          <div className="evo-group-head">
            <b>工具进化</b>
            <span>{tools.length} 条 · 只读，状态筛选仅适用于技能</span>
          </div>
          {tools.map((rec) => {
            const state = toolStatus(rec.status);
            return (
              <ContextTarget key={rec.id} label="工具进化操作" items={[
                ['查看详情', () => setToolDetail(rec)],
                ['复制内容', () => void copyText(`${rec.capability_id}\n${rec.description ?? ''}`, '进化记录')],
              ]}><article className="evo">
                <div className="evo-top">
                  <span className="e-ico">
                    <Icon name="i-code" />
                  </span>
                  <b>{rec.capability_id}</b>
                  <span className={`pill ${state.pill}`}>{state.label}</span>
                </div>
                <p>{rec.description || '（没有描述）'}</p>
                <div className="diff">
                  <span className={rec.compile_output === 'Success' ? 'add' : 'del'}>
                    编译 {rec.compile_output || '—'}
                  </span>
                  <span style={{ color: 'var(--fg-3)' }}>
                    第 {rec.attempt} / {rec.max_attempts} 次
                  </span>
                </div>
                <div className="evo-foot">
                  <span className="mono">{relativeTime(rec.created_at)}</span>
                  <button className="btn" onClick={() => setToolDetail(rec)}>
                    详情
                  </button>
                </div>
              </article></ContextTarget>
            );
          })}
        </div>
      )}

      {triggering && <TriggerEvolutionModal onClose={() => setTriggering(false)} />}
      {detail && <ProposalDetail proposal={detail} onClose={() => setDetail(null)} />}
      {toolDetail && <ToolEvolutionDetail record={toolDetail} onClose={() => setToolDetail(null)} />}
    </section>
  );
}

function ProposalDetail({ proposal, onClose }: { proposal: Proposal; onClose: () => void }) {
  return (
    <Modal
      title={proposal.title}
      sub={proposal.statusLabel}
      onClose={onClose}
      width={680}
      footer={
        <>
          <span className="mono" style={{ fontSize: 10.5, color: 'var(--fg-3)' }}>
            {proposal.id}
          </span>
          <span className="spacer" />
          {proposal.active ? (
            <button className="btn" onClick={() => void store.stopEvolution(proposal.id)}>
              停止
            </button>
          ) : (
            <button className="btn" onClick={() => void store.resumeEvolution(proposal.id)}>
              恢复
            </button>
          )}
          <button className="btn" onClick={onClose}>
            关闭
          </button>
        </>
      }
    >
      <div className="field">
        <label>摘要</label>
        <p style={{ fontSize: 12, lineHeight: 1.7, color: 'var(--fg-2)' }}>{proposal.desc}</p>
      </div>
      <div className="field-row">
        <div className="field">
          <label>技能</label>
          <span className="set-val" style={{ alignSelf: 'flex-start' }}>
            {proposal.skillName ?? '—'}
          </span>
        </div>
        <div className="field">
          <label>状态</label>
          <span className="set-val" style={{ alignSelf: 'flex-start' }}>
            {proposal.statusLabel ?? '—'}
          </span>
        </div>
        <div className="field">
          <label>尝试次数</label>
          <span className="set-val" style={{ alignSelf: 'flex-start' }}>
            {proposal.del.replace('第 ', '').replace(' 次', '') || '—'}
          </span>
        </div>
      </div>
      {proposal.reason && (
        <div className="field">
          <label>触发原因</label>
          <p style={{ fontSize: 11.5, color: 'var(--fg-2)' }}>{proposal.reason}</p>
        </div>
      )}
      <div className="field">
        <label>补丁</label>
        {proposal.diff ? (
          <pre className="file-pre" style={{ maxHeight: 320 }}>
            {proposal.diff}
          </pre>
        ) : (
          <span className="hint">这条记录没有附带 diff（可能还在生成阶段）。</span>
        )}
      </div>
      <p className="hint" style={{ fontSize: 10, color: 'var(--fg-4)' }}>
        {proposal.meta}
      </p>
    </Modal>
  );
}

/**
 * 工具进化详情。只读：网关没有针对工具进化的 stop / resume / delete 路由
 * （只有 `/v1/evolution/tool-versions/:id` 查历史版本），所以这里不放按钮，
 * 也不假装能操作。
 */
function ToolEvolutionDetail({
  record,
  onClose,
}: {
  record: ToolEvolutionRecord;
  onClose: () => void;
}) {
  const state = toolStatus(record.status);
  const feedback = record.feedback_history ?? [];
  return (
    <Modal
      title={record.capability_id}
      sub={`工具进化 · ${state.label}`}
      onClose={onClose}
      width={680}
      footer={
        <>
          <span className="mono" style={{ fontSize: 10.5, color: 'var(--fg-3)' }}>
            {record.id}
          </span>
          <span className="spacer" />
          <button className="btn primary" onClick={onClose}>
            关闭
          </button>
        </>
      }
    >
      <div className="field">
        <label>为什么生成</label>
        <p style={{ fontSize: 12, lineHeight: 1.7, color: 'var(--fg-2)' }}>
          {record.description || '（没有记录原因）'}
        </p>
      </div>
      <div className="field-row">
        <div className="field">
          <label>状态</label>
          <span className="set-val" style={{ alignSelf: 'flex-start' }}>
            {state.label}
          </span>
        </div>
        <div className="field">
          <label>尝试</label>
          <span className="set-val" style={{ alignSelf: 'flex-start' }}>
            第 {record.attempt} 次 / 上限 {record.max_attempts}
          </span>
        </div>
        <div className="field">
          <label>创建</label>
          <span className="set-val" style={{ alignSelf: 'flex-start' }}>
            {relativeTime(record.created_at)}
          </span>
        </div>
      </div>
      {record.artifact_path && (
        <div className="field">
          <label>生成的脚本</label>
          <span className="set-val" style={{ alignSelf: 'flex-start', wordBreak: 'break-all' }}>
            {record.artifact_path}
          </span>
        </div>
      )}
      {record.compile_output && (
        <div className="field">
          <label>编译输出</label>
          <pre className="task-pre">{record.compile_output}</pre>
        </div>
      )}
      {feedback.length > 0 && (
        <div className="field">
          <label>重试反馈（{feedback.length} 条）</label>
          <pre className="task-pre" style={{ maxHeight: 180 }}>
            {feedback
              .map((f) => `#${f.attempt}${f.stage ? ` · ${f.stage}` : ''}\n${f.feedback}`)
              .join('\n\n')}
          </pre>
        </div>
      )}
      {record.source_code && (
        <div className="field">
          <label>源码</label>
          <pre className="file-pre" style={{ maxHeight: 260 }}>
            {record.source_code}
          </pre>
        </div>
      )}
      <p className="hint" style={{ fontSize: 10, color: 'var(--fg-4)' }}>
        工具进化只读：网关没有暂停 / 删除接口。要重新生成，去技能页对触发它的技能重新发起进化。
      </p>
    </Modal>
  );
}

/**
 * 手动触发进化。
 * 网关要求 skill_name + description 都非空，所以必须让用户选技能、写原因；
 * 技能列表来自 /v1/skills（进化页本身不加载它，这里按需拉一次）。
 */
function TriggerEvolutionModal({ onClose }: { onClose: () => void }) {
  const app = useApp();
  const skills = app.skills.flatMap(item => item.rawName ? [{ ...item, rawName: item.rawName }] : []);
  const [skill, setSkill] = useState(skills[0]?.rawName ?? '');
  const [desc, setDesc] = useState('');
  const busy = Boolean(app.pending['evo:trigger']);
  const valid = skill.trim().length > 0 && desc.trim().length > 0;

  useEffect(() => {
    if (app.live && app.skills.length === 0) void store.load('skills');
  }, [app.live, app.skills.length]);

  // 技能是异步拉回来的：挂载时列表还是空的，默认值要等它到了再补，
  // 否则 select 显示第一项、state 却是空串，「触发」按钮永远点不动。
  useEffect(() => {
    if (!skill && skills.length > 0) setSkill(skills[0]?.rawName ?? '');
  }, [skill, skills]);

  async function submit(): Promise<void> {
    if (!valid || busy) return;
    const ok = await store.triggerEvolution(skill, desc);
    if (ok) onClose();
  }

  return (
    <Modal
      title="触发一次技能进化"
      sub="让网关针对某个技能改一版实现，改完给你 diff 审"
      onClose={onClose}
      width={520}
      footer={
        <>
          <span className="spacer" />
          <button className="btn" onClick={onClose}>
            取消
          </button>
          <button className="btn primary" onClick={() => void submit()} disabled={!valid || busy}>
            {busy ? '提交中…' : '触发'}
          </button>
        </>
      }
    >
      <div className="field">
        <label>技能</label>
        {skills.length > 0 ? (
          <Dropdown variant="standard" label="技能" value={skill} choose={setSkill} searchable={skills.length > 7}
            items={skills.map(item => ({ value: item.rawName, label: `${item.name}${item.status === 'on' ? '' : '（已停用）'}` }))} />
        ) : (
          <span className="hint">还没有可用技能，先去技能页装一个。</span>
        )}
      </div>
      <div className="field">
        <label>要它改进什么</label>
        <textarea
          rows={4}
          value={desc}
          placeholder="例如：处理带合并单元格的表格时总是错位，希望先检测表头再读数据"
          onChange={(e) => setDesc(e.target.value)}
        />
        <span className="hint">这段文字会作为进化任务的输入，写清现象比写「优化一下」有用。</span>
      </div>
      <p className="hint" style={{ fontSize: 10, color: 'var(--fg-4)' }}>
        进化会真的改写技能实现，完成后在列表里点「详情」看 diff，不满意可以回滚。
      </p>
    </Modal>
  );
}
