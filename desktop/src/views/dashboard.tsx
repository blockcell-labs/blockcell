import { useEffect, useMemo, useState } from 'react';
import { Icon } from '../components/icons';
import { Busy, Empty, LoadError, Skeleton } from '../components/ui';
import { API } from '../lib/api';
import type { ToolEntry } from '../lib/api';
import { store, useApp } from '../lib/store';

const DOT: Record<string, string> = {
  run: 'var(--green)',
  wait: 'var(--amber)',
  ok: 'var(--blue)',
  fail: 'var(--red)',
};

export function DashboardView() {
  const app = useApp();
  const load = app.loads.stats;
  const model = app.dashboard;
  const agent = app.filters.dashboard ?? 'all';
  const firstLoad = app.live && load.loading && app.stats === null;
  const max = Math.max(1, ...model.chart.map((d) => d.v));
  const today = model.chart[model.chart.length - 1]?.v ?? 0;
  const peak = Math.max(...model.chart.map((d) => d.v), 0);
  // 左侧「智能体」列表选中的那个，只影响最近运行这一栏
  const recent = agent === 'all' ? model.recent : model.recent.filter((r) => r.agent === agent);

  // 失败分布不编：按失败任务的 error 首句归堆，没有失败就不显示这块
  const failures = useMemo(() => {
    const buckets = new Map<string, number>();
    for (const task of app.tasks) {
      if (task.state !== 'fail') continue;
      const reason = (task.error || '未记录原因').split('\n')[0].slice(0, 22);
      buckets.set(reason, (buckets.get(reason) ?? 0) + 1);
    }
    return [...buckets].sort((a, b) => b[1] - a[1]);
  }, [app.tasks]);

  function exportCsv(): void {
    const lines = ['日期,当天活跃会话数'];
    for (const point of model.chart) lines.push(`${point.day},${point.v}`);
    lines.push('', '指标,数值');
    for (const card of model.cards) lines.push(`${card.label},${card.value}${card.unit}`);
    const blob = new Blob([`\ufeff${lines.join('\n')}`], { type: 'text/csv;charset=utf-8' });
    const url = URL.createObjectURL(blob);
    const anchor = document.createElement('a');
    anchor.href = url;
    anchor.download = '总览-最近7天.csv';
    document.body.appendChild(anchor);
    anchor.click();
    anchor.remove();
    window.setTimeout(() => URL.revokeObjectURL(url), 4000);
    store.toast('已导出最近 7 天的统计');
  }

  return (
    <section className="view">
      <div className="view-head">
        <div className="seg">
          <button className="on">最近 7 天</button>
        </div>
        <div style={{ display: 'flex', gap: 6, alignItems: 'center' }}>
          {load.loading && app.stats && <Busy label="刷新中" />}
          <button className="btn" onClick={() => store.refresh('stats')} disabled={load.loading}>
            <Icon name="i-refresh" style={{ width: 12, height: 12, verticalAlign: -2 }} /> 刷新
          </button>
          <button className="btn" onClick={exportCsv}>
            <Icon name="i-ext" style={{ width: 12, height: 12, verticalAlign: -2 }} /> 导出 CSV
          </button>
        </div>
      </div>

      {app.live && load.error && (
        <LoadError
          message={`统计没取到：${load.error}`}
          retrying={load.loading}
          onRetry={() => store.refresh('stats')}
        />
      )}

      {firstLoad ? (
        <>
          <div className="grid-4">
            <Skeleton rows={1} height={86} />
            <Skeleton rows={1} height={86} />
            <Skeleton rows={1} height={86} />
            <Skeleton rows={1} height={86} />
          </div>
          <div className="cols" style={{ marginTop: 10 }}>
            <Skeleton rows={1} height={186} />
            <Skeleton rows={1} height={186} />
          </div>
        </>
      ) : (
        <>
          <div className="grid-4">
            {model.cards.map((stat) => (
              <div className="stat" key={stat.label}>
                <div className="s-label">{stat.label}</div>
                <div className="s-value">
                  {stat.value}
                  <small>{stat.unit}</small>
                </div>
                <div className={`s-delta ${stat.up ? 'up' : 'down'}`}>
                  <Icon name={stat.up ? 'i-up' : 'i-dn'} />
                  {stat.delta}
                </div>
              </div>
            ))}
          </div>

          <div className="cols">
            <div className="panel">
              <div className="panel-head">
                <b>每日活跃会话</b>
                <span>
                  今天 {today} 个 · 峰值 {peak}
                </span>
              </div>
              <div className="panel-body">
                {/*
                  7 天全是 0 时不要画一排 2px 的小横杠 —— 看起来像图表坏了。
                  直接说清楚「这 7 天没有会话更新」，数据本身是真实的 0。
                */}
                {peak === 0 ? (
                  <div className="chart-empty">
                    <b>最近 7 天没有会话更新</b>
                    <span>
                      这张图按会话的 updated_at 分天统计「当天有更新的会话数」，不是消息条数。
                      发一条指令后这里就会有数据。
                    </span>
                  </div>
                ) : (
                  <div className="chart">
                    {model.chart.map((d, i) => (
                      <div
                        className={`col${i === model.chart.length - 1 ? ' accent' : ''}`}
                        key={d.day}
                        title={`${d.day}：${d.v} 个会话有更新`}
                      >
                        <i style={{ height: `${Math.max(2, (d.v / max) * 100)}%` }} />
                        <span>{d.day}</span>
                      </div>
                    ))}
                  </div>
                )}
                <div className="legend">
                  <span>
                    <i style={{ background: 'var(--rust)' }} />
                    当天有更新的会话数
                  </span>
                  <span>
                    <i style={{ background: 'var(--green)' }} />
                    今天
                  </span>
                </div>
              </div>
            </div>

            <div className="panel">
              <div className="panel-head">
                <b>最近运行</b>
                <span>{agent === 'all' ? '全部智能体' : agent}</span>
                <button className="btn" onClick={() => { store.setView('tasks'); store.setFilter('tasks', 'all'); }}>查看任务</button>
              </div>
              <div className="panel-body">
                {recent.length === 0 && (
                  <div className="tl-empty">还没有运行记录。发一条指令试试。</div>
                )}
                {recent.map((run, i) => (
                  <div className="run-row" key={`${run.title}-${i}`}>
                    <span className="st" style={{ background: DOT[run.state] }} />
                    <span className="r-txt">
                      <b>{run.title}</b>
                      <span>{run.meta}</span>
                    </span>
                    <span className="r-time">{run.time}</span>
                  </div>
                ))}
              </div>
            </div>
          </div>

          {failures.length > 0 ? (
            <div className="panel" style={{ marginTop: 10 }}>
              <div className="panel-head">
                <b>失败分布</b>
                <span>按错误首句归堆 · {failures.reduce((n, [, c]) => n + c, 0)} 次失败</span>
                <button className="btn" onClick={() => { store.setView('tasks'); store.setFilter('tasks', 'fail'); }}>查看失败任务</button>
              </div>
              <div className="panel-body" style={{ display: 'flex', gap: 10, flexWrap: 'wrap' }}>
                {failures.map(([reason, count], i) => (
                  <div className="stat" style={{ flex: '1 1 180px' }} key={reason}>
                    <div className="s-label" title={reason}>
                      {reason}
                    </div>
                    <div className="s-value">
                      {count}
                      <small>次</small>
                    </div>
                    <div className="bar" style={{ marginTop: 6 }}>
                      <i
                        style={{
                          width: `${(count / failures[0][1]) * 100}%`,
                          background: i === 0 ? 'var(--rust)' : 'var(--amber)',
                        }}
                      />
                    </div>
                  </div>
                ))}
              </div>
            </div>
          ) : (
            <div className="panel" style={{ marginTop: 10 }}>
              <div className="panel-head">
                <b>失败分布</b>
                <span>最近没有失败</span>
              </div>
              <div className="panel-body">
                <div className="tl-empty">当前任务列表里没有失败记录。</div>
              </div>
            </div>
          )}

          {app.stats && (
            <div className="more-bar" style={{ marginTop: 12 }}>
              <span className="mono">
                active_tasks {app.stats.active_tasks} · memory {app.stats.memory_items} · tools{' '}
                {app.stats.tools_count} · uptime{' '}
                {Math.floor(app.stats.uptime_secs / 60)} 分钟
              </span>
            </div>
          )}

          <ToolsPanel />

          {app.live && model.recent.length === 0 && model.cards.every((c) => c.value === '0') && (            <Empty
              icon="i-dash"
              title="还没有数据"
              hint="总览的数字来自网关的 /v1/stats 与会话记录。跑一个任务后这里就有曲线了。"
              action={
                <button className="btn primary" onClick={() => store.newSession()}>
                  去发第一条指令
                </button>
              }
            />
          )}
        </>
      )}
    </section>
  );
}

/**
 * 工具注册表。
 * `/v1/tools` 是网关里**真正注册了**的工具，不是文档里的清单 —— 所以这里的数字
 * 就是模型这一轮能看到的候选集（`visibility` 决定是否进 schema）。
 * 103 个条目一屏放不下，给个检索框和可见性分段，默认只列前 12 个。
 */
function ToolsPanel() {
  const app = useApp();
  const [tools, setTools] = useState<ToolEntry[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);
  const [query, setQuery] = useState('');
  const [only, setOnly] = useState<'all' | 'visible' | 'hidden'>('all');
  const [expanded, setExpanded] = useState(false);
  const [nonce, setNonce] = useState(0);

  useEffect(() => {
    if (!app.live) return;
    let alive = true;
    setLoading(true);
    setError(null);
    void API.tools()
      .then((res) => {
        if (alive) setTools(res.tools ?? []);
      })
      .catch((err: unknown) => {
        if (alive) setError(err instanceof Error ? err.message : String(err));
      })
      .finally(() => {
        if (alive) setLoading(false);
      });
    return () => {
      alive = false;
    };
  }, [app.live, nonce]);

  const list = useMemo(() => {
    const q = query.trim().toLowerCase();
    return (tools ?? []).filter((tool) => {
      if (only === 'visible' && tool.visibility !== 'visible') return false;
      if (only === 'hidden' && tool.visibility === 'visible') return false;
      if (!q) return true;
      return tool.name.toLowerCase().includes(q) || (tool.description ?? '').toLowerCase().includes(q);
    });
  }, [tools, query, only]);

  if (!app.live) return null;

  const shown = expanded ? list : list.slice(0, 12);

  return (
    <div className="panel" style={{ marginTop: 10 }}>
      <div className="panel-head">
        <b>工具注册表</b>
        <div style={{ display: 'flex', alignItems: 'center', gap: 4 }}>
          <span>
            {tools ? `${tools.length} 个已注册` : loading ? '读取中…' : '—'}
            {tools ? ` · ${tools.filter((t) => t.visibility === 'visible').length} 个对模型可见` : ''}
          </span>
          <button
            className="icon-btn"
            style={{ width: 22, height: 22 }}
            title="重新读取工具清单"
            disabled={loading}
            onClick={() => setNonce((n) => n + 1)}
          >
            <Icon name="i-refresh" style={{ width: 12, height: 12 }} />
          </button>
        </div>
      </div>
      <div className="panel-body">
        {error && (
          <LoadError
            message={`工具清单读取失败：${error}`}
            retrying={loading}
            onRetry={() => setNonce((n) => n + 1)}
          />
        )}
        {!tools && loading && <Skeleton rows={2} height={22} />}
        {tools && (
          <>
            <div className="tool-bar">
              <label className="search" style={{ height: 25, width: 210 }}>
                <Icon name="i-search" />
                <input
                  value={query}
                  placeholder="搜工具名或说明"
                  onChange={(e) => setQuery(e.target.value)}
                />
              </label>
              <div className="seg" style={{ height: 25 }}>
                {(
                  [
                    ['all', '全部'],
                    ['visible', '可见'],
                    ['hidden', '隐藏'],
                  ] as const
                ).map(([id, label]) => (
                  <button key={id} className={only === id ? 'on' : ''} onClick={() => setOnly(id)}>
                    {label}
                  </button>
                ))}
              </div>
              <span className="spacer" />
              <span className="mono" style={{ fontSize: 9.5, color: 'var(--fg-3)' }}>
                {list.length} 条匹配
              </span>
            </div>

            <div className="tool-list">
              {shown.map((tool) => (
                <div className="tool-row" key={tool.name}>
                  <span className="t-name mono">{tool.name}</span>
                  {tool.visibility && tool.visibility !== 'visible' && (
                    <span className="tag" style={{ flex: 'none' }}>
                      {tool.visibility}
                    </span>
                  )}
                  <span className="t-desc" title={tool.description ?? ''}>
                    {(tool.description ?? '（无说明）').split('\n')[0]}
                  </span>
                </div>
              ))}
              {list.length === 0 && <div className="tl-empty">没有匹配的工具。</div>}
            </div>

            {list.length > 12 && (
              <button className="btn ghost" style={{ marginTop: 6 }} onClick={() => setExpanded((v) => !v)}>
                {expanded ? '收起' : `展开全部 ${list.length} 个`}
              </button>
            )}
          </>
        )}
      </div>
    </div>
  );
}
