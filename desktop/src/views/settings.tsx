import { useEffect, useMemo, useRef, useState } from 'react';
import { Icon } from '../components/icons';
import { SettingRow as Row, Switch } from '../components/fields';
import { Busy, LoadError, Skeleton } from '../components/ui';
import { configBool, configNumber, configString, modelSaveError, withConfigValue } from '../lib/config';
import { ModelSettings } from './model-settings';
import { store, useApp } from '../lib/store';
import { ChannelPanel, PersonaPanel, RawConfigModal } from './settings-panels';
import { DesktopPanel } from './desktop-panel';

/** 网关里是枚举值，界面上说人话 */
const MISSING_FILE_POLICY: Record<string, string> = {
  fallback_to_safe_default: '回退到安全默认',
  deny: '直接拒绝',
  create_parent: '自动建父目录',
  ask: '先问我',
};

export function SettingsView() {
  const app = useApp();
  const draft = app.configDraft;
  const [advanced, setAdvanced] = useState(false);
  const [rawOpen, setRawOpen] = useState(false);

  const dirty = draft !== null;
  const stale = dirty && draft._revision !== app.config?._revision;
  const saving = Boolean(app.pending['config:save']);

  /**
   * 左侧「设置分组」点了就滚到对应分组。
   * 依赖 filterSeq 而不是选中值：同一个分组连点两次也要能再滚回来。
   */
  const section = app.filters.settings;
  const lastSeq = useRef(0);
  useEffect(() => {
    if (!section || app.filterSeq === lastSeq.current) return;
    lastSeq.current = app.filterSeq;
    if (section === 'advanced') setAdvanced(true);
    // 等高级项展开、布局稳定后再滚，否则滚到的是展开前的位置
    const timer = window.setTimeout(() => {
      // 不用 smooth：无头/低帧率环境下平滑滚动会被丢掉，这里要的是「一定到」
      document.getElementById(`set-${section}`)?.scrollIntoView({ block: 'start' });
    }, section === 'advanced' ? 80 : 0);
    return () => window.clearTimeout(timer);
  }, [section, app.filterSeq]);

  const load = app.loads.config;
  const doc = draft ?? app.config;
  const modelError = useMemo(() => draft && app.config ? modelSaveError(draft, app.config) : '', [draft, app.config]);

  function patch(path: string[], value: unknown): void {
    if (!doc || saving || !app.live) return;
    store.setConfigDraft(withConfigValue(store.getSnapshot().configDraft ?? doc, path, value));
  }

  async function save(): Promise<void> {
    if (!draft || saving || stale || modelError) return;
    await store.saveConfig(draft);
  }

  async function discard(): Promise<void> {
    const confirmed = await store.confirmDialog({ title: '还原设置？', body: '尚未保存的设置修改将丢失。',
      danger: true, confirmLabel: '丢弃修改' });
    if (confirmed && store.getSnapshot().configDraft === draft) store.setConfigDraft(null);
  }

  const workspace = configString(doc, ['agents', 'defaults', 'workspace'], '—');
  const contextLimit = configNumber(doc, ['agents', 'defaults', 'maxContextTokens'], 0);
  const temperature = configNumber(doc, ['agents', 'defaults', 'temperature'], 0.7);
  const maxIterations = configNumber(doc, ['agents', 'defaults', 'maxToolIterations'], 0);
  const firstLoad = app.live && load.loading && doc === null;

  return (
    <section className="view">
      <div className="view-head split settings-actions">
        <div style={{ display: 'flex', gap: 6, alignItems: 'center' }}>
          <button className="btn" onClick={() => setAdvanced((v) => !v)}>
            <Icon
              name="i-chev-d"
              style={{
                width: 12,
                height: 12,
                verticalAlign: -2,
                transform: advanced ? 'rotate(180deg)' : undefined,
              }}
            />
            {advanced ? '收起高级项' : '展开高级项'}
          </button>
          {dirty && (
            <span className="pill wait" style={{ height: 19, fontSize: 9.5 }}>
              {stale ? '配置已更新，请先备份草稿再还原' : '有未保存的修改'}
            </span>
          )}
        </div>
        <div style={{ display: 'flex', gap: 6, alignItems: 'center' }}>
          {load.loading && doc && <Busy label="读取中" />}
          <button className="btn" onClick={() => void store.reloadConfig()} disabled={!app.live || saving || load.loading}>
            <Icon name="i-refresh" style={{ width: 12, height: 12, verticalAlign: -2 }} /> 重新读取
          </button>
          <button
            className="btn"
            disabled={!dirty || saving}
            onClick={() => void discard()}
            title="丢弃当前修改"
          >
            还原
          </button>
          <button
            className="btn primary"
            disabled={!dirty || stale || saving || !app.live || !!modelError}
            onClick={() => void save()}
          >
            {app.pending['config:save'] ? '保存中…' : '保存到 config.json5'}
          </button>
        </div>
      </div>

      {!dirty && app.savedRevision && app.savedRevision === app.config?._revision && (
        <div className="setup-guide" role="status">配置已保存。请重启网关使配置生效，重新读取不会重启服务。
          <button className="btn" onClick={() => store.setView('chat')}>返回会话</button>
        </div>
      )}
      {modelError && <div className="load-error" role="alert">{modelError}</div>}
      {!app.live && (
        <div className="load-error" style={{ borderColor: 'var(--line-2)', background: 'var(--panel-2)' }}>
          <Icon name="i-shield" />
          <span className="le-txt">
            当前是演示模式，设置项不可写。启动网关后这里会读出真实的 config.json5。
          </span>
        </div>
      )}

      {app.live && load.error && (
        <LoadError
          message={`配置没读到：${load.error}`}
          retrying={load.loading}
          onRetry={() => store.refresh('config')}
        />
      )}

      {firstLoad && (
        <div className="set-grid">
          <Skeleton rows={4} height={44} />
          <Skeleton rows={4} height={44} />
          <Skeleton rows={4} height={44} />
          <Skeleton rows={4} height={44} />
        </div>
      )}

      {!firstLoad && (
        <div className="set-grid">
          <div className="panel" id="set-model">
            <div className="panel-head">
              <b>模型</b>
              <span>保存后重启网关生效</span>
            </div>
            <div className="panel-body" style={{ paddingTop: 2 }}>
              {doc && app.config && <ModelSettings doc={doc} saved={app.config} disabled={!app.live || saving || stale}
                onChange={next => store.setConfigDraft(next)} />}
              <Row
                title="上下文上限"
                desc="超过后自动压缩最旧的工具结果"
                right={
                  <input
                    className="set-input"
                    value={String(contextLimit)}
                    disabled={!doc}
                    inputMode="numeric"
                    onChange={(e) =>
                      patch(
                        ['agents', 'defaults', 'maxContextTokens'],
                        Number(e.target.value.replace(/[^\d]/g, '')) || 0,
                      )
                    }
                  />
                }
              />
              <Row
                title="温度"
                desc="0 更确定，1 更发散"
                right={
                  <input
                    className="set-input"
                    value={showFloat(temperature)}
                    disabled={!doc}
                    onChange={(e) => {
                      const next = Number(e.target.value);
                      patch(['agents', 'defaults', 'temperature'], Number.isFinite(next) ? next : 0.7);
                    }}
                  />
                }
              />
              <Row
                title="最大工具轮次"
                desc="单轮对话里最多调用多少次工具"
                right={
                  <input
                    className="set-input"
                    value={String(maxIterations)}
                    disabled={!doc}
                    inputMode="numeric"
                    onChange={(e) =>
                      patch(
                        ['agents', 'defaults', 'maxToolIterations'],
                        Number(e.target.value.replace(/[^\d]/g, '')) || 0,
                      )
                    }
                  />
                }
              />
              <Row
                title="工作区"
                desc="智能体读写文件的根目录"
                right={<span className="set-val">{workspace}</span>}
              />
            </div>
          </div>

          <div className="panel" id="set-perm">
            <div className="panel-head">
              <b>权限与沙箱</b>
              <span>桌面只负责把确认送到你面前</span>
            </div>
            <div className="panel-body" style={{ paddingTop: 2 }}>
              <Row
                title="路径访问控制"
                desc="按 path_access.json5 限制可读写范围"
                right={
                  <Switch
                    on={configBool(doc, ['security', 'pathAccess', 'enabled'], false)}
                    disabled={!doc}
                    onToggle={() =>
                      patch(
                        ['security', 'pathAccess', 'enabled'],
                        !configBool(doc, ['security', 'pathAccess', 'enabled'], false),
                      )
                    }
                  />
                }
              />
              <Row
                title="缺失文件策略"
                desc="目标文件不存在时怎么处理"
                right={
                  <span className="set-val">
                    {MISSING_FILE_POLICY[
                      configString(doc, ['security', 'pathAccess', 'missingFilePolicy'], '')
                    ] ??
                      configString(doc, ['security', 'pathAccess', 'missingFilePolicy'], '—')}
                  </span>
                }
              />
              <Row
                title="策略文件"
                desc="改动后需重载配置"
                right={
                  <span className="set-val">
                    {configString(doc, ['security', 'pathAccess', 'policyFile'], '—')}
                  </span>
                }
              />
              <Row
                title="网络代理"
                desc="出站请求走这个代理，留空表示直连"
                right={
                  <input
                    className="set-input"
                    value={configString(doc, ['network', 'proxy'], '')}
                    placeholder="http://127.0.0.1:7890"
                    disabled={!doc}
                    onChange={(e) => patch(['network', 'proxy'], e.target.value || null)}
                  />
                }
              />
              <Row
                title="当前会话权限"
                desc="在聊天输入框切换。完全访问仅对当前智能体和会话有效，断线自动清除。"
                right={store.fullAccess ? (
                  <button className="btn danger" disabled={store.permissionBusy} onClick={() => store.setFullAccess(false)}>恢复默认权限</button>
                ) : <span className="set-val">{store.permissionLabel}</span>}
              />
            </div>
          </div>

          <div className="panel" id="set-memory">
            <div className="panel-head">
              <b>进化与记忆</b>
              <span>网关自动改进的开关</span>
            </div>
            <div className="panel-body" style={{ paddingTop: 2 }}>
              <Row
                title="技能进化"
                desc="观察到重复失败后自动改技能实现"
                right={
                  <Switch
                    on={configBool(doc, ['evolution', 'enabled'], false)}
                    disabled={!doc}
                    onToggle={() =>
                      patch(['evolution', 'enabled'], !configBool(doc, ['evolution', 'enabled'], false))
                    }
                  />
                }
              />
              <Row
                title="进化冷却"
                desc="两次进化之间至少间隔多少分钟"
                right={
                  <input
                    className="set-input"
                    value={String(configNumber(doc, ['evolution', 'cooldownMinutes'], 0))}
                    disabled={!doc}
                    inputMode="numeric"
                    onChange={(e) =>
                      patch(
                        ['evolution', 'cooldownMinutes'],
                        Number(e.target.value.replace(/[^\d]/g, '')) || 0,
                      )
                    }
                  />
                }
              />
              <Row
                title="自动记忆"
                desc="从会话里抽取稳定事实与偏好"
                right={
                  <Switch
                    on={configBool(doc, ['memory', 'memorySystem', 'autoMemoryEnabled'], false)}
                    disabled={!doc}
                    onToggle={() =>
                      patch(
                        ['memory', 'memorySystem', 'autoMemoryEnabled'],
                        !configBool(doc, ['memory', 'memorySystem', 'autoMemoryEnabled'], false),
                      )
                    }
                  />
                }
              />
              <Row
                title="会话压缩"
                desc="长会话压成结论，丢弃过程"
                right={
                  <Switch
                    on={configBool(doc, ['memory', 'memorySystem', 'compactEnabled'], false)}
                    disabled={!doc}
                    onToggle={() =>
                      patch(
                        ['memory', 'memorySystem', 'compactEnabled'],
                        !configBool(doc, ['memory', 'memorySystem', 'compactEnabled'], false),
                      )
                    }
                  />
                }
              />
            </div>
          </div>

          <div className="panel" id="set-appearance">
            <div className="panel-head">
              <b>外观</b>
              <span>只影响这个桌面端</span>
            </div>
            <div className="panel-body" style={{ paddingTop: 2 }}>
              <Row
                title="主题"
                desc="深色或浅色，只存在本机"
                right={
                  <div className="seg" style={{ height: 24 }}>
                    {(
                      [
                        ['dark', '深色'],
                        ['light', '浅色'],
                      ] as const
                    ).map(([id, label]) => (
                      <button
                        key={id}
                        className={app.theme === id ? 'on' : ''}
                        onClick={() => store.setTheme(id)}
                      >
                        {label}
                      </button>
                    ))}
                  </div>
                }
              />
              <Row
                title="密度"
                desc="紧凑模式缩小行高与间距"
                right={
                  <div className="seg" style={{ height: 24 }}>
                    {(
                      [
                        ['cozy', '舒适'],
                        ['compact', '紧凑'],
                      ] as const
                    ).map(([id, label]) => (
                      <button
                        key={id}
                        className={app.density === id ? 'on' : ''}
                        onClick={() => store.setDensity(id)}
                      >
                        {label}
                      </button>
                    ))}
                  </div>
                }
              />
              <Row title="对话字号" desc="消息正文和输入框同步调整" right={
                <div className="seg" role="group" aria-label="对话字号">
                  {([['standard', '标准'], ['large', '大号']] as const).map(([size, label]) => (
                    <button key={size} aria-pressed={app.chatSize === size} className={app.chatSize === size ? 'on' : ''}
                      onClick={() => store.setChatSize(size)}>{label}</button>
                  ))}
                </div>
              } />
              <Row title="输入方式" desc="⌘Enter 始终发送，Shift+Enter 换行" right={
                <div className="seg" role="group" aria-label="输入方式">
                  {([false, true] as const).map(enabled => (
                    <button key={String(enabled)} aria-pressed={app.enterSends === enabled}
                      className={app.enterSends === enabled ? 'on' : ''} onClick={() => store.setEnterSends(enabled)}>
                      {enabled ? '回车发送' : '回车换行'}
                    </button>
                  ))}
                </div>
              } />
            </div>
          </div>

          <DesktopPanel />
          <ChannelPanel />
          <PersonaPanel />
        </div>
      )}

      {advanced && (
        <div className="panel" id="set-advanced" style={{ marginTop: 10 }}>
          <div className="panel-head">
            <b>高级</b>
            <span>改这些之前先看文档；保存后需要重启网关</span>
          </div>
          <div className="panel-body" style={{ paddingTop: 2 }}>
            <Row
              title="网关监听"
              desc="host:port，0.0.0.0 表示允许局域网访问"
              right={
                <span className="set-val">
                  {configString(doc, ['gateway', 'host'], '—')}:{configNumber(doc, ['gateway', 'port'], 0)}
                </span>
              }
            />
            <Row
              title="API token"
              desc="HTTP 走 Bearer，WS 走子协议；读取时被掩码"
              right={<span className="set-val">{configString(doc, ['gateway', 'apiToken'], '—')}</span>}
            />
            <Row
              title="日志级别"
              desc="排查问题时用 debug"
              right={
                <select
                  className="set-select"
                  value={configString(doc, ['log', 'level'], 'info')}
                  disabled={!doc}
                  onChange={(e) => patch(['log', 'level'], e.target.value)}
                >
                  {['error', 'warn', 'info', 'debug', 'trace'].map((level) => (
                    <option key={level} value={level}>
                      {level}
                    </option>
                  ))}
                </select>
              }
            />
            <Row
              title="意图路由"
              desc="按意图裁剪工具集，减少模型看到的 schema"
              right={
                <Switch
                  on={configBool(doc, ['intentRouter', 'enabled'], false)}
                  disabled={!doc}
                  onToggle={() =>
                    patch(
                      ['intentRouter', 'enabled'],
                      !configBool(doc, ['intentRouter', 'enabled'], false),
                    )
                  }
                />
              }
            />
            <Row
              title="cron tick 间隔"
              desc="调度器多久检查一次待触发任务"
              right={
                <span className="set-val">
                  {configNumber(doc, ['cronTickIntervalSecs'], 0)} s
                </span>
              }
            />
            <Row
              title="配置文件"
              desc="~/.blockcell/config.json5"
              right={
                <span className="set-val">
                  {app.health?.version ? `gateway ${app.health.version}` : '—'}
                </span>
              }
            />
            <Row
              title="原始配置"
              desc="上面这些开关覆盖不到的部分，直接改 JSON5 全文"
              right={
                <button className="btn" disabled={!app.live || saving} onClick={() => setRawOpen(true)}>
                  <Icon name="i-code" style={{ width: 12, height: 12, verticalAlign: -2 }} /> 打开编辑器
                </button>
              }
            />
          </div>
        </div>
      )}

      {rawOpen && <RawConfigModal onClose={() => setRawOpen(false)} />}
    </section>
  );
}

/**
 * 温度这类 f32 字段，网关存回来是 0.6000000238418579。
 * 直接塞进输入框会让人以为配置被改坏了，这里按 3 位小数显示。
 */
function showFloat(value: number): string {
  return String(Number(value.toFixed(3)));
}
