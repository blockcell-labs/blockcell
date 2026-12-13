import { useState } from 'react';
import { Icon } from '../components/icons';
import { Busy, Empty, LoadError, Modal, Skeleton } from '../components/ui';
import { store, useApp } from '../lib/store';
import { copyText } from '../lib/clipboard';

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
  const [creating, setCreating] = useState(false);
  const [detailId, setDetail] = useState<string | null>(null);
  const detail = detailId ? app.memory.flatMap(group => group.rows).find(row => row.id === detailId) : undefined;
  function clearSearch() {
    store.setFilter('memory', 'all');
    store.setMemoryQuery('');
  }
  const load = app.loads.memory;
  const stats = app.memoryStats;
  const query = app.memoryQuery;
  const scope = app.filters.memory ?? 'all';
  const firstLoad = app.live && load.loading && app.memory.length === 0 && !stats;
  const groups = scope === 'all' ? app.memory : app.memory.filter((g) => g.id === scope);
  const total = groups.reduce((n, g) => n + g.rows.length, 0);

  const cards: [string, string, string][] = stats
    ? [
        ['记忆总量', String(stats.total_active), '条'],
        ['长期记忆', String(stats.long_term), '条'],
        ['短期记忆', String(stats.short_term), '条'],
        ['回收站', String(stats.deleted_in_recycle_bin), '条'],
      ]
    : [
        ['记忆总量', '—', '条'],
        ['长期记忆', '—', '条'],
        ['短期记忆', '—', '条'],
        ['回收站', '—', '条'],
      ];

  return (
    <section className="view">
      <div className="view-head">
        <div style={{ display: 'flex', gap: 6, alignItems: 'center' }}>
          {load.loading && <Busy label="检索中" />}
          <button className="btn" onClick={() => store.refresh('memory')} disabled={load.loading}>
            <Icon name="i-refresh" style={{ width: 12, height: 12, verticalAlign: -2 }} /> 刷新
          </button>
          <button
            className="btn"
            onClick={clearSearch}
            disabled={!query && scope === 'all'}
          >
            清空检索
          </button>
        </div>
        <div style={{ display: 'flex', gap: 6, alignItems: 'center' }}>
          <button className="btn primary" onClick={() => setCreating(true)} disabled={!app.live}>
            <Icon name="i-plus" style={{ width: 12, height: 12, verticalAlign: -2 }} /> 记一条
          </button>
        </div>
      </div>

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

      {stats?.vector && (
        <div className="more-bar" style={{ justifyContent: 'flex-start', marginTop: 8 }}>
          <span className="mono">
            向量后端 {stats.vector.backend ?? '未配置'} ·{' '}
            {stats.vector.enabled ? (stats.vector.healthy === false ? '不健康' : '可用') : '未启用'} ·
            待写入 {stats.vector.pending_upserts} · 待删除 {stats.vector.pending_deletes}
          </span>
        </div>
      )}

      <label className="mem-search" style={{ marginTop: 12 }}>
        <Icon name="i-search" />
        <input
          data-page-search
          value={query}
          placeholder="语义检索，例如「构建门禁」「配色习惯」…（回车立即检索）"
          onChange={(e) => store.setMemoryQuery(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === 'Enter') {
              e.preventDefault();
              store.refresh('memory');
            }
          }}
        />
        {query && <span className="mem-hit">{total} 条命中</span>}
        <span className="kbd">⏎</span>
      </label>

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

      {groups.map((group) => (
        <div className="panel mem-sec" key={group.id}>
          <div className="panel-head">
            <b>{group.title}</b>
            <span>
              {group.rows.length} 条 · {group.desc}
            </span>
          </div>
          <div className="panel-body" style={{ paddingTop: 0, paddingBottom: 0 }}>
            {group.rows.map((row) => (
              <div className="mem-row" key={row.id}>
                <div className="m-txt">
                  <b>{row.title}</b>
                  <p>{row.body}</p>
                  <div className="m-meta">
                    {row.meta.map((m) => (
                      <em key={m}>{m}</em>
                    ))}
                  </div>
                </div>
                <div className="mem-acts">
                  {row.hit && <span className="mem-hit">{row.hit}</span>}
                  <button className="btn" onClick={() => setDetail(row.id)}>查看全文</button>
                  <button
                    className="icon-btn"
                    title="删除记忆"
                    disabled={app.pending[`memory:delete:${row.id}`]}
                    onClick={() => void store.deleteMemory(row.id)}
                  >
                    <Icon name="i-x" />
                  </button>
                </div>
              </div>
            ))}
          </div>
        </div>
      ))}

      {detail && <Modal title={detail.title} sub="记忆详情" width={600} onClose={() => setDetail(null)} footer={<>
        <button className="btn" onClick={() => void copyText(detail.content ?? detail.body, '正文')}>复制正文</button>
        <button className="btn" onClick={() => setDetail(null)}>关闭</button>
      </>}>
        <p className="hint">{detail.meta.join(' · ')}</p>
        <pre className="task-pre">{detail.content ?? detail.body}</pre>
      </Modal>}
      {!firstLoad && groups.length === 0 && (
        <Empty
          icon="i-mem"
          title={
            query
              ? `没有命中「${query}」的记忆`
              : scope !== 'all'
                ? '这个作用域下没有记忆'
                : '还没有记忆'
          }
          hint={
            query
              ? '换个说法试试；语义检索对同义词不总是命中。'
              : scope !== 'all'
                ? '切到「全部记忆」看看其他作用域。'
                : '记忆在会话中自动抽取：稳定的项目事实、你的偏好、跨会话的结论。'
          }
          action={
            query ? (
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
          <select value={type} onChange={(e) => setType(e.target.value)}>
            {TYPES.map(([id, label]) => (
              <option key={id} value={id}>
                {label}（{id}）
              </option>
            ))}
          </select>
        </div>
        <div className="field">
          <label>重要度</label>
          <select value={importance} onChange={(e) => setImportance(e.target.value)}>
            {IMPORTANCE.map(([value, label]) => (
              <option key={value} value={value}>
                {label}（{value}）
              </option>
            ))}
          </select>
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
