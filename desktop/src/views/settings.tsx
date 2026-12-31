import { Dropdown } from '../components/Dropdown';
import { PageActions } from '../components/page-actions';
import { useEffect, useMemo, useRef, useState, type ReactNode } from 'react';
import { Icon } from '../components/icons';
import { SettingRow as Row, Switch } from '../components/fields';
import { Busy, LoadError, Skeleton } from '../components/ui';
import { backgroundSwitches, configBool, configNumber, configString, configValue, modelSaveError, withBackgroundSwitch, withConfigValue } from '../lib/config';
import { ModelSettings } from './model-settings';
import { TeamSettings } from './team-settings';
import { teamConfig, teamError } from '../lib/team';
import { store, useApp } from '../lib/store';
import { isTauri } from '../lib/tauri';
import { ChannelPanel, PersonaPanel, RawConfigModal } from './settings-panels';
import { DesktopPanel } from './desktop-panel';
import { WebPanel } from './web-panel';
import { UsagePanel } from './usage';

/** 网关里是枚举值，界面上说人话 */
const MISSING_FILE_POLICY: Record<string, string> = {
  fallback_to_safe_default: '回退到安全默认',
  deny: '直接拒绝',
  create_parent: '自动建父目录',
  ask: '先问我',
};

const BACKGROUND_SETTINGS = [
  ['ghost', 'Ghost', '按计划维护工作区，并在会话中捕获经验、后台复盘。'],
  ['memory', '自动记忆', '自动提取会话摘要、长期事实和偏好。关闭后仍可手动管理和检索记忆。'],
  ['learning', '自动学习', '达到使用阈值后，自动发起技能和记忆审查（Nudge / Review）。'],
] as const;

function RetainedPanel({ active, children }: { active: boolean; children: ReactNode }) {
  const [visited, setVisited] = useState(active);
  useEffect(() => { if (active) setVisited(true); }, [active]);
  return active || visited ? <div hidden={!active}>{children}</div> : null;
}

export function SettingsView() {
  const app = useApp();
  const draft = app.configDraft;
  const section = app.filters.settings ?? 'model';
  const shared = ['model', 'team', 'perm', 'memory', 'advanced'].includes(section);
  const [rawOpen, setRawOpen] = useState(false);

  const dirty = draft !== null;
  const stale = dirty && draft._revision !== app.config?._revision;
  const saving = Boolean(app.pending['config:save']);

  const root = useRef<HTMLElement>(null);
  useEffect(() => { root.current?.parentElement?.scrollTo(0, 0); }, [section]);

  const load = app.loads.config;
  const doc = draft ?? app.config;
  const background = backgroundSwitches(doc);
  const budgetPath = ['agents', 'defaults', 'maxToolIterations'];
  const maxIterations = configValue(doc, budgetPath);
  const invalidBudget = maxIterations !== undefined && (typeof maxIterations !== 'number' || !Number.isInteger(maxIterations) || maxIterations < 1 || maxIterations > 0xffffffff);
  const modelConfigError = useMemo(() => draft && app.config ? modelSaveError(draft, app.config) : '', [draft, app.config]);
  const modelError = invalidBudget ? '工具调用次数上限必须是 1 至 4294967295 的整数' : modelConfigError || teamError(teamConfig(doc));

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
  const firstLoad = shared && app.live && load.loading && doc === null;

  return (
    <section className="view settings-view" ref={root}>
      {shared && <div className="view-head split settings-actions">
        <div style={{ display: 'flex', gap: 6, alignItems: 'center' }}>
          <span className="hint">保存或还原会影响所有配置分组的草稿</span>
          {dirty && (
            <span className="pill wait" style={{ height: 19, fontSize: 9.5 }}>
              {stale ? '配置已更新，请先备份草稿再还原' : '有未保存的修改'}
            </span>
          )}
        </div>
        <PageActions>
          {load.loading && doc && <Busy label="读取中" />}
          <button className="icon-btn" aria-label="重新读取" title="重新读取" onClick={() => void store.reloadConfig()} disabled={!app.live || saving || load.loading}>
            <Icon name="i-refresh" style={{ width: 12, height: 12, verticalAlign: -2 }} />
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
        </PageActions>
      </div>}

      {shared && !dirty && app.savedRevision && app.savedRevision === app.config?._revision && (
        <div className="setup-guide" role="status">{section === 'model' && app.health?.needs_model_setup && isTauri() ? <>
          配置已保存。重启本地网关后即可使用默认模型。
          <button className="btn primary" disabled={!!app.pending['gateway:restart'] || app.conn !== 'ready'} onClick={() => void store.restartGateway()}>重启网关</button>
        </> : '配置已保存。智能体设置从下一条消息生效，进化与记忆、自动路由等设置需重启网关生效。'}
          <button className="btn" onClick={() => store.setView('chat')}>返回会话</button>
        </div>
      )}
      {shared && modelError && <div className="load-error" role="alert">{modelError}
        {section !== 'model' && <button className="btn" onClick={() => store.setFilter('settings', 'model')}>检查模型</button>}
      </div>}
      {shared && !app.live && (
        <div className="load-error" style={{ borderColor: 'var(--line-2)', background: 'var(--panel-2)' }}>
          <Icon name="i-shield" />
          <span className="le-txt">
            当前是演示模式，设置项不可写。启动网关后这里会读出真实的 config.json5。
          </span>
        </div>
      )}

      {shared && app.live && load.error && (
        <LoadError
          message={`配置没读到：${load.error}`}
          retrying={load.loading}
          onRetry={() => store.refresh('config')}
        />
      )}

      {firstLoad && (
        <div className="set-grid">
          <Skeleton rows={4} height={44} />
        </div>
      )}

      {!firstLoad && (
        <div className="set-grid">
          {section === 'team' && doc && <TeamSettings doc={doc} disabled={!app.live || saving || stale} change={value => patch(['agents', 'team'], value)} />}
          {section === 'model' && <div className="panel" id="set-model">
            <div className="panel-head">
              <b>模型</b>
              <span>会话模型保存后立即可选</span>
            </div>
            <div className="panel-body" style={{ paddingTop: 2 }}>
              {doc && app.config && <ModelSettings doc={doc} saved={app.config} needsSetup={app.health?.needs_model_setup} disabled={!app.live || saving || stale}
                onSetup={!draft && app.agentId === 'default' && app.health?.needs_model_setup ? () => store.openModelSetup() : undefined}
                onApply={next => {
                  store.setConfigDraft(next);
                  if (!draft && app.config && !modelSaveError(next, app.config) && store.getSnapshot().configDraft === next) {
                    void store.saveConfig(next);
                  }
                }}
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
                title="工具调用次数上限"
                desc="每条消息所有工具合计可调用的次数"
                right={
                  <input
                    className="set-input"
                    value={String(maxIterations ?? '')}
                    aria-invalid={invalidBudget}
                    disabled={!doc}
                    inputMode="numeric"
                    onChange={(e) =>
                      patch(
                        budgetPath,
                        /^[1-9]\d{0,9}$/.test(e.target.value) ? Number(e.target.value) : e.target.value,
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
          </div>}

          {section === 'perm' && <div className="panel" id="set-perm">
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
          </div>}

          {section === 'memory' && <div className="panel" id="set-memory">
            <div className="panel-head">
              <b>进化与记忆</b>
              <span>Desktop、Web V2 和 CLI 共用，保存后请重启网关和已运行的 CLI</span>
            </div>
            <div className="panel-body" style={{ paddingTop: 2 }}>
              {BACKGROUND_SETTINGS.map(([name, title, desc]) => (
                <Row key={name} title={title} desc={desc} right={
                  <Switch
                    label={title}
                    on={background[name]}
                    disabled={!doc || saving || !app.live}
                    onToggle={() => {
                      const current = store.getSnapshot().configDraft ?? doc;
                      if (current && !saving && app.live) {
                        store.setConfigDraft(withBackgroundSwitch(current, name, !backgroundSwitches(current)[name]));
                      }
                    }}
                  />
                } />
              ))}
              <Row
                title="技能进化"
                desc="观察到重复失败后自动改技能实现"
                right={
                  <Switch
                    on={configBool(doc, ['evolution', 'enabled'], true)}
                    disabled={!doc}
                    onToggle={() =>
                      patch(['evolution', 'enabled'], !configBool(doc, ['evolution', 'enabled'], true))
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
                title="会话压缩"
                desc="长会话压成结论，丢弃过程"
                right={
                  <Switch
                    on={configBool(doc, ['memory', 'memorySystem', 'compactEnabled'], true)}
                    disabled={!doc}
                    onToggle={() =>
                      patch(
                        ['memory', 'memorySystem', 'compactEnabled'],
                        !configBool(doc, ['memory', 'memorySystem', 'compactEnabled'], true),
                      )
                    }
                  />
                }
              />
            </div>
          </div>}

          {section === 'appearance' && <div className="panel" id="set-appearance">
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
              <Row title="工作步骤" desc="简洁只显示摘要，标准展示当前步骤，详细保留展开的过程。阶段回复始终可见。" right={
                <div className="seg" role="group" aria-label="工作步骤">
                  {([['compact','简洁'], ['standard','标准'], ['detailed','详细']] as const).map(([mode,label]) => (
                    <button key={mode} aria-label={`${label}步骤`} aria-pressed={app.chatSteps === mode} className={app.chatSteps === mode ? 'on' : ''}
                      onClick={() => store.setChatSteps(mode)}>{label}</button>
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
          </div>}

          {section === 'usage' && <UsagePanel key={app.agentId}/>}
          {section === 'desktop' && <DesktopPanel />}
          {section === 'web' && <WebPanel />}
          <RetainedPanel active={section === 'channel'}><ChannelPanel /></RetainedPanel>
          <RetainedPanel active={section === 'persona'}><PersonaPanel /></RetainedPanel>
        </div>
      )}

      {!firstLoad && section === 'advanced' && (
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
                <Dropdown variant="standard" label="日志级别" disabled={!doc} value={configString(doc, ['log', 'level'], 'info')}
                  choose={value => patch(['log', 'level'], value)} items={['error', 'warn', 'info', 'debug', 'trace'].map(value => ({ value, label: value }))} />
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
