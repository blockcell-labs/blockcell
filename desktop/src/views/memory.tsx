import { Dropdown } from '../components/Dropdown';
import { PageActions, RefreshAction } from '../components/page-actions';
import { useMemo, useState } from 'react';
import { memorySuggestions } from '../lib/memory-quality';
import { Icon } from '../components/icons';
import { Busy, Empty, LoadError, Modal, Skeleton } from '../components/ui';
import { store, useApp } from '../lib/store';
import { copyText } from '../lib/clipboard';
import { ContextTarget } from '../components/context-menu';
import { MemoryEditModal, type MemoryKind } from './memory-edit-modal';

/** memory_upsert 接受的 type，顺序按"人最可能想记的"排 */
const TYPES: [string, string][] = [
  ['fact', '事实'],
  ['preference', '偏好'],
  ['project', '项目'],
  ['task', '任务'],
  ['note', '笔记'],
  ['glossary', '术语'],
  ['contact', '联系人'],
  ['snippet', '片段'],
  ['policy', '规则'],
];

/** 重要度是 0.0–1.0 的浮点，不是 1–5 的整数 */
const IMPORTANCE: [string, string][] = [
  ['0.2', '可忽略'],
  ['0.4', '一般'],
  ['0.6', '默认'],
  ['0.8', '重要'],
  ['1', '关键'],
];

export function MemoryView() {
  const app = useApp();
  return <MemoryCenter key={app.agentId} />;
}

function MemoryCenter() {
  const app = useApp();
  const [creating, setCreating] = useState(false);
  const [editing, setEditing] = useState<MemoryKind | null>(null);
  const [detailId, setDetail] = useState<string | null>(null);
  const [edit, setEdit] = useState<{ original: string; draft: string; other?: { id: string; expected: string } } | null>(null);
  const inferredOnly = app.memoryInferred;
  const detail = detailId ? app.memory.flatMap(group => group.rows).find(row => row.id === detailId) : undefined;
  const reviewing = Boolean(detail && app.pending[`memory:review:${detail.id}`]);
  function closeDetail() {
    setEdit(null);
    setDetail(null);
  }
  function clearSearch() {
    store.setFilter('memory', 'all');
    store.filterInferred(false);
    store.setMemoryQuery('');
  }
  const load = app.loads.memory;
  const stats = app.memoryStats;
  const query = app.memoryQuery;
  const scope = app.filters.memory ?? 'all';
  const suggestions = useMemo(() => memorySuggestions(app.memory
    .filter(group => scope === 'all' || group.id === scope)
    .flatMap(group => group.rows).filter(row => !inferredOnly || row.canonical?.source === 'inferred')), [app.memory, scope, inferredOnly]);
  const firstLoad = app.live && load.loading && app.memory.length === 0 && !stats;
  const selected = scope === 'all' ? app.memory : app.memory.filter((group) => group.id === scope);
  const groups = inferredOnly ? selected.map(group => ({ ...group,
    rows: group.rows.filter(row => row.canonical?.source === 'inferred'),
  })).filter(group => group.rows.length) : selected.filter(group => !query || group.rows.length);
  const total = groups.reduce((n, g) => n + g.rows.length, 0);

  const cards: [string, string, string][] = stats
    ? [
        ['记忆总量', String(stats.total_active), '条'],
        ['用户画像', String(stats.profile ?? '—'), '条'],
        ['长期记忆', String(stats.long_term), '条'],
        ['短期记忆', String(stats.short_term), '条'],
      ]
    : [
        ['记忆总量', '—', '条'],
        ['用户画像', '—', '条'],
        ['长期记忆', '—', '条'],
        ['短期记忆', '—', '条'],
      ];

  return (
    <section className="view">
      <PageActions>
        {load.loading && <Busy label="检索中" />}
        <RefreshAction loading={load.loading} refresh={() => store.refresh('memory')} />
        <button className="btn primary" onClick={() => setCreating(true)} disabled={!app.live}>
          <Icon name="i-plus" style={{ width: 12, height: 12, verticalAlign: -2 }} /> 记一条
        </button>
      </PageActions>

      <div className="grid-4">
        {cards.map(([label, value, unit]) => (
          <div className="stat" key={label}>
            <div className="s-label">{label}</div>
            <div className="s-value">
              {value}
              <small>{unit}</small>
            </div>
          </div>
        ))}
      </div>

      {stats?.capacity && <details className="stat" style={{ marginTop: 8 }}>
        <summary style={{ cursor: 'pointer' }}>记忆健康检查 · 当前范围 {suggestions.length ? `${suggestions.length} 项待整理` : '未发现明显问题'}</summary>
        <p className="hint">根据文字相似度、否定词、数字和明确的截止日期提示，仅供核对。不会自动修改记忆。</p>
        {suggestions.map(({ row, other, reason }) => <div key={`${row.id}:${reason}`} className="more-bar" style={{ justifyContent: 'flex-start' }}>
          <strong>{reason}</strong><button className="btn" onClick={() => setDetail(row.id)}>{row.title}</button>
          {other && <><button className="btn" onClick={() => setDetail(other.id)}>{other.title}</button>
            <button className="btn" onClick={() => {
              setDetail(row.id);
              setEdit({ original: row.content!, draft: row.content!.replace(/\s*\n\s*/g, ' '), other: { id: other.canonical!.id, expected: other.content! } });
            }}>预览合并</button></>}
        </div>)}
      </details>}

      {stats?.vector && (
        <div className="more-bar" style={{ justifyContent: 'flex-start', marginTop: 8 }}>
          <span className="mono">
            向量后端 {typeof stats.vector.backend === 'string' ? stats.vector.backend : stats.vector.enabled ? '已配置' : '未配置'} ·{' '}
            {stats.vector.enabled ? (stats.vector.healthy === false ? '不健康' : '可用') : '未启用'} ·
            待写入 {stats.vector.pending_upserts} · 待删除 {stats.vector.pending_deletes}
          </span>
        </div>
      )}

      <div className="mem-search" style={{ marginTop: 12 }}>
        <Icon name="i-search" />
        <input
          data-page-search
          aria-label="检索记忆"
          value={query}
          placeholder="搜索用户画像、长期知识和短期记忆…"
          onChange={(e) => store.setMemoryQuery(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === 'Enter') {
              e.preventDefault();
              store.refresh('memory');
            }
          }}
        />
        {stats?.profile != null && <button className="btn" aria-pressed={inferredOnly} onClick={() => store.filterInferred(!inferredOnly)}>
          {inferredOnly ? '显示全部来源' : '只看自动推断'}
        </button>}
        {(query || inferredOnly) && <span className="mem-hit">{total} 条命中</span>}
        <span className="kbd">⏎</span>
        {(query || inferredOnly || scope !== 'all') && <button className="btn ghost" onClick={clearSearch}>清空检索</button>}
      </div>

      {app.live && load.error && (
        <LoadError
          message={`记忆检索失败：${load.error}`}
          retrying={load.loading}
          onRetry={() => store.refresh('memory')}
        />
      )}

      {firstLoad && (
        <div style={{ marginTop: 12 }}>
          <Skeleton rows={4} height={62} />
        </div>
      )}

      {groups.map((group) => {
        const profile = group.id === 'profile';
        const kind = profile ? 'profile' : group.id === 'long_term' ? 'memory' : null;
        const capacity = kind && stats?.capacity?.[kind];
        const ratio = capacity ? Math.max(capacity.used / capacity.limit,
          capacity.raw_limit ? (capacity.raw_used ?? 0) / capacity.raw_limit : 0) : 0;
        return (
        <div className="panel mem-sec" key={group.id}>
          <div className="panel-head">
            <b>{group.title}</b>
            <span>
              {group.rows.length} 条 · {group.desc}
            </span>
            {app.live && kind && <button className="btn" style={{ marginLeft: 'auto' }} aria-label={`编辑${group.title}`}
              onClick={() => setEditing(kind)}>编辑</button>}
          </div>
          <div className="panel-body" style={{ paddingTop: 0, paddingBottom: 0 }}>
            {!group.rows.length && kind && app.live && <div className="tl-empty">
              <p>{profile ? '告诉我如何称呼你，或写下你的交流偏好。' : '在这里记录跨会话保留的项目事实、经验和重要决策。'}</p>
              <button className="btn" onClick={() => setEditing(kind)}>{profile ? '填写用户画像' : '添加长期记忆'}</button>
            </div>}
            {group.rows.map((row) => (
              <ContextTarget key={row.id} label="记忆操作" items={[
                [row.canonical ? '查看与管理' : '查看全文', () => { setEdit(null); setDetail(row.id); }],
                ['复制正文', () => void copyText(row.content ?? row.body, '正文')],
                !!row.canonical && !!row.content && ['修正', () => {
                  setDetail(row.id); setEdit({ original: row.content!, draft: row.content! });
                }, app.pending[`memory:review:${row.id}`]],
                row.canonical ? ['遗忘', () => void store.reviewMemory(row.id, 'forget'), app.pending[`memory:review:${row.id}`], true]
                  : ['删除记忆', () => void store.deleteMemory(row.id), app.pending[`memory:delete:${row.id}`], true],
              ]}><div className="mem-row">
                <div className="m-txt">
                  {!row.canonical && <b>{row.title}</b>}
                  <p>{row.body}</p>
                  <div className="m-meta">
                    {row.meta.map((m) => (
                      <em key={m}>{m}</em>
                    ))}
                  </div>
                </div>
                <div className="mem-acts">
                  {row.hit && <span className="mem-hit">{row.hit}</span>}
                  <button className="btn" onClick={() => { setEdit(null); setDetail(row.id); }}>{row.canonical ? '查看与管理' : '查看全文'}</button>
                  {!row.canonical && <button
                    className="icon-btn"
                    title="删除记忆"
                    disabled={app.pending[`memory:delete:${row.id}`]}
                    onClick={() => void store.deleteMemory(row.id)}
                  >
                    <Icon name="i-x" />
                  </button>}
                </div>
              </div></ContextTarget>
            ))}
            {capacity && <div className="mem-capacity">
              <progress aria-label={`${group.title}容量`} max={capacity.limit} value={capacity.used} />
              {capacity.used.toLocaleString()} / {capacity.limit.toLocaleString()} 字符
              {ratio >= 0.8 && <span role="status">{ratio >= 1 ? '空间已满，请精简记忆' : ratio >= 0.9 ? '已暂停自动新增，仍可手动整理' : '空间即将用完，建议整理记忆'}</span>}
            </div>}
          </div>
        </div>
      ); })}

      {editing && <MemoryEditModal kind={editing} agent={app.agentId} onClose={() => setEditing(null)} />}

      {detail && <Modal title={detail.canonical ? '管理记忆' : detail.title} sub="记忆详情" width={600} onClose={closeDetail} footer={<>
        {edit ? <>
          <button className="btn" disabled={reviewing} onClick={() => setEdit(null)}>取消</button>
          <button className="btn primary" disabled={reviewing || edit.original !== detail.content || !edit.draft.trim() || (!edit.other && edit.draft.trim() === edit.original)}
            onClick={async () => { if (await store.reviewMemory(detail.id, edit.other ? 'merge' : 'correct', edit.draft.trim(), edit.other)) closeDetail(); }}>{edit.other ? '确认合并为一条' : '保存并确认'}</button>
        </> : <>
          {detail.canonical && <>
            <button className="btn" disabled={reviewing} onClick={async () => { if (await store.reviewMemory(detail.id, 'forget')) closeDetail(); }}>遗忘</button>
            <button className="btn" disabled={reviewing} onClick={() => setEdit({ original: detail.content!, draft: detail.content! })}>修正</button>
            {detail.canonical.source !== 'user_statement' && <button className="btn primary" disabled={reviewing}
              onClick={async () => { if (await store.reviewMemory(detail.id, 'confirm')) closeDetail(); }}>确认属实</button>}
          </>}
          <button className="btn" onClick={() => void copyText(detail.content ?? detail.body, '正文')}>复制正文</button>
          <button className="btn" onClick={closeDetail}>关闭</button>
        </>}
      </>}>
        <p className="hint">{detail.meta.join(' · ')}</p>
        {edit ? <div className="field">
          {edit.other && <><pre className="task-pre">{edit.original}</pre><pre className="task-pre">{edit.other.expected}</pre>
            <span className="hint">将以以下内容替换两条原文，默认只保留第一条。请核对并补充需要保留的信息。</span></>}
          <label>{edit.other ? '合并后的记忆' : '修正后的记忆'}</label>
          <input value={edit.draft} disabled={reviewing} onChange={event => setEdit({ ...edit, draft: event.target.value })} />
          <span className="hint">{edit.original !== detail.content ? '原文已变化，请取消后重新编辑。' : '保存后会替换原文，旧内容不再自动写入。'}</span>
        </div> : <pre className="task-pre">{detail.content ?? detail.body}</pre>}
      </Modal>}
      {!firstLoad && groups.length === 0 && (
        <Empty
          icon="i-mem"
          title={
            inferredOnly ? '当前范围没有匹配的自动推断' : query
              ? `没有命中「${query}」的记忆`
              : scope !== 'all'
                ? '这个作用域下没有记忆'
                : '还没有记忆'
          }
          hint={
            query || inferredOnly
              ? '试试更短的关键词，或清空筛选条件。'
              : scope !== 'all'
                ? '切到「全部记忆」看看其他作用域。'
                : '点击「记一条」保存事实或偏好。会话摘要和后台巡检记录不在这里展示。'
          }
          action={
            query || inferredOnly ? (
              <button className="btn" onClick={clearSearch}>
                清空检索
              </button>
            ) : scope !== 'all' ? (
              <button className="btn" onClick={() => store.setFilter('memory', 'all')}>
                看全部记忆
              </button>
            ) : undefined
          }
        />
      )}

      {creating && <CreateMemoryModal onClose={() => setCreating(false)} />}
    </section>
  );
}

/**
 * 手动记一条记忆。
 * 网关这一步是跑 `memory_upsert` 工具，只有 `content` 必填；`scope` 只能填 short_term
 * （长期记忆由抽取流程写）。所以这里把"会过期"这件事说清楚，别让人以为写进去是永久的。
 */
function CreateMemoryModal({ onClose }: { onClose: () => void }) {
  const app = useApp();
  const [content, setContent] = useState('');
  const [type, setType] = useState('fact');
  const [title, setTitle] = useState('');
  const [tags, setTags] = useState('');
  // 网关的 memory_upsert 要求 importance ∈ [0.0, 1.0]，写成 1..5 会被直接打回
  const [importance, setImportance] = useState('0.6');
  const busy = Boolean(app.pending['memory:create']);

  async function submit(): Promise<void> {
    const ok = await store.createMemory({
      content: content.trim(),
      type,
      title: title.trim() || undefined,
      tags: tags
        .split(/[,，\s]+/)
        .map((t) => t.trim())
        .filter(Boolean),
      importance: Number(importance) || undefined,
    });
    if (ok) onClose();
  }

  return (
    <Modal
      title="记一条记忆"
      sub="写入短期记忆，之后会参与检索"
      width={520}
      onClose={onClose}
      footer={
        <>
          <span className="spacer" />
          <button className="btn" onClick={onClose}>
            取消
          </button>
          <button
            className="btn primary"
            disabled={!content.trim() || busy || !app.live}
            onClick={() => void submit()}
          >
            {busy ? '写入中…' : '写入'}
          </button>
        </>
      }
    >
      <div className="field">
        <label>内容（必填）</label>
        <textarea
          value={content}
          rows={4}
          placeholder="例如：这个仓库只在 main 上开发，不建分支。"
          onChange={(e) => setContent(e.target.value)}
        />
        <span className="hint">写具体、能独立成立的句子；太笼统的条目检索时排不上。</span>
      </div>
      <div className="field-row">
        <div className="field">
          <label>类型</label>
          <Dropdown variant="standard" label="记忆类型" value={type} choose={setType}
            items={TYPES.map(([value, label]) => ({ value, label: `${label}（${value}）` }))} />
        </div>
        <div className="field">
          <label>重要度</label>
          <Dropdown variant="standard" label="重要度" value={importance} choose={setImportance}
            items={IMPORTANCE.map(([value, label]) => ({ value, label: `${label}（${value}）` }))} />
        </div>
      </div>
      <div className="field">
        <label>标题（可选）</label>
        <input value={title} placeholder="列表里显示的名字，留空则截取内容首句" onChange={(e) => setTitle(e.target.value)} />
      </div>
      <div className="field">
        <label>标签（可选）</label>
        <input value={tags} placeholder="逗号分隔，例如：构建, 约定" onChange={(e) => setTags(e.target.value)} />
      </div>
      {!app.live && (
        <div className="load-error" style={{ borderColor: 'var(--line-2)', background: 'var(--panel-2)' }}>
          <Icon name="i-shield" />
          <span className="le-txt">演示模式下不写记忆，先启动网关。</span>
        </div>
      )}
    </Modal>
  );
}
