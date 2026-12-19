import { useCallback, useEffect, useMemo, useState } from 'react';
import { Icon } from '../components/icons';
import { SettingRow, Switch } from '../components/fields';
import { Busy, Modal } from '../components/ui';
import { API } from '../lib/api';
import type { ChannelInfo, RawConfigResponse } from '../lib/api';
import { store, useApp } from '../lib/store';

/* ------------------------------------------------------------------ */
/* 通道                                                                */
/* ------------------------------------------------------------------ */

/**
 * 通道面板。
 * 读 `/v1/channels` 而不是 `/v1/channels/status`：前者带 `fields`（可编辑凭据）与 `enabled`。
 * 写只传用户真正改过的字段；密钥字段读回来是 `********`，原样回传等于「不改」。
 */
export function ChannelPanel() {
  const app = useApp();
  const [channels, setChannels] = useState<ChannelInfo[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [openId, setOpenId] = useState<string | null>(null);
  const [draft, setDraft] = useState<Record<string, string>>({});

  const load = useCallback(async () => {
    try {
      const res = await API.channels();
      setChannels(res.channels ?? []);
      setError(null);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
  }, []);

  useEffect(() => {
    if (!app.live) return;
    void load();
  }, [app.live, load]);

  function openEditor(channel: ChannelInfo): void {
    if (openId === channel.id) {
      setOpenId(null);
      return;
    }
    setOpenId(channel.id);
    // 草稿从当前值起，密钥位保持掩码：不动就发回掩码，网关会跳过
    const next: Record<string, string> = {};
    for (const field of channel.fields) next[field.key] = field.value ?? '';
    setDraft(next);
  }

  async function save(channel: ChannelInfo, enabled?: boolean): Promise<void> {
    const changed: Record<string, string> = {};
    for (const field of channel.fields) {
      const value = draft[field.key] ?? '';
      if (value !== (field.value ?? '')) changed[field.key] = value;
    }
    if (Object.keys(changed).length === 0 && enabled === undefined) {
      store.toast('没有改动');
      return;
    }
    const ok = await store.updateChannel(channel.id, { fields: changed, enabled });
    if (ok) {
      await load();
      if (enabled === undefined) setOpenId(null);
    }
  }

  const connected = channels?.filter((c) => c.enabled && c.configured).length ?? 0;

  return (
    <div className="panel" id="set-channel">
      <div className="panel-head">
        <b>通道</b>
        <span>{channels ? `${connected} 个已配置并启用 · 共 ${channels.length} 个` : '读取中…'}</span>
      </div>
      <div className="panel-body" style={{ paddingTop: 2 }}>
        {error && <div className="tl-empty">通道清单读取失败：{error}</div>}
        {!channels && !error && <div className="tl-empty">正在读取 /v1/channels…</div>}
        {channels?.length === 0 && <div className="tl-empty">网关没有配置任何通道。</div>}

        {channels?.map((channel) => {
          const editing = openId === channel.id;
          const saving = app.pending[`channel:save:${channel.id}`];
          return (
            <div className="chan" key={channel.id}>
              <SettingRow
                title={channel.name}
                desc={
                  channel.enabled
                    ? channel.configured
                      ? `已启用 · ${channel.listenerCount ?? 0} 个监听${channel.ownerAgent ? ` · 归属 ${channel.ownerAgent}` : ''}`
                      : '已启用但凭据不全，重启后不会连接'
                    : '已停用，网关不会连接这个平台'
                }
                right={
                  <div style={{ display: 'flex', gap: 6, alignItems: 'center' }}>
                    <button className="btn ghost" onClick={() => openEditor(channel)}>
                      {editing ? '收起' : '凭据'}
                    </button>
                    <Switch
                      on={channel.enabled}
                      disabled={saving}
                      label={`${channel.name} 启停`}
                      onToggle={() => void save(channel, !channel.enabled)}
                    />
                  </div>
                }
              />

              {editing && (
                <div className="chan-fields">
                  {channel.fields.length === 0 && (
                    <span className="hint">这个通道没有可编辑字段，只能启停。</span>
                  )}
                  {channel.fields.map((field) => (
                    <label className="chan-field" key={field.key}>
                      <span>{field.label}</span>
                      <input
                        className="set-input"
                        value={draft[field.key] ?? ''}
                        placeholder={
                          field.secret
                            ? // 掩码就是"已存过值"的证据；空串说明从来没填
                              field.value === '********'
                              ? '保持原值（不改就留着）'
                              : '未设置'
                            : '留空表示不设置'
                        }
                        spellCheck={false}
                        autoComplete="off"
                        onChange={(e) => setDraft({ ...draft, [field.key]: e.target.value })}
                      />
                    </label>
                  ))}
                  <div className="chan-acts">
                    <span className="hint">
                      密钥位显示为 <code>********</code> 时表示保持原值；保存写的是 config.json5，
                      重启网关后生效。
                    </span>
                    <span className="spacer" />
                    <button className="btn" onClick={() => openEditor(channel)} disabled={saving}>
                      取消
                    </button>
                    <button
                      className="btn primary"
                      onClick={() => void save(channel)}
                      disabled={saving || !app.live}
                    >
                      {saving ? '保存中…' : '保存字段'}
                    </button>
                  </div>
                </div>
              )}
            </div>
          );
        })}

        <SettingRow
          title="通知"
          desc="完成与失败的通知由网关下发，桌面端跟随系统通知权限"
          right={<span className="set-val">跟随系统</span>}
        />
      </div>
    </div>
  );
}

/* ------------------------------------------------------------------ */
/* 人格文件                                                            */
/* ------------------------------------------------------------------ */

export function PersonaPanel() {
  const app = useApp();
  return <div className="panel" id="set-persona">
    <div className="panel-head"><b>人格设定</b><span>在文件管理中编辑当前智能体的设定</span></div>
    <div className="panel-body">
      {[
        ['行为规范', 'AGENTS.md', '工作原则、执行方式和行为边界'],
        ['性格与表达', 'SOUL.md', '个性、语气和交流风格'],
      ].map(([label, path, hint]) => <SettingRow key={path} title={label} desc={`${hint} · ${path}`}
        right={<button className="btn" disabled={!app.live} title={path} onClick={() => store.editMarkdown(path)}>编辑 ↗</button>} />)}
      <SettingRow title="用户画像" desc="称呼、偏好和个人背景在记忆中管理。" right={
        <button className="btn ghost" onClick={() => store.showProfile()}>管理用户画像 →</button>} />
    </div>
  </div>;
}

/* ------------------------------------------------------------------ */
/* 原始配置                                                            */
/* ------------------------------------------------------------------ */

/**
 * 原始 config.json5 编辑器。
 * 只收整篇文本（`PUT /v1/config/raw` 没有字段级 patch），服务端会先跑
 * `validate_config_for_startup`，校验不过直接返回 status:error，**文件不会被改**。
 * 所以失败时留在编辑器里改，不要关。
 */
export function RawConfigModal({ onClose }: { onClose: () => void }) {
  const app = useApp();
  const [snapshot, setSnapshot] = useState<RawConfigResponse | null>(null);
  const [text, setText] = useState('');
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    let alive = true;
    setBusy(true);
    void API.configRaw()
      .then((res) => {
        if (!alive) return;
        setSnapshot(res);
        setText(res.content);
      })
      .catch((err: unknown) => {
        if (alive) setError(err instanceof Error ? err.message : String(err));
      })
      .finally(() => {
        if (alive) setBusy(false);
      });
    return () => {
      alive = false;
    };
  }, []);

  const dirty = snapshot !== null && text !== snapshot.content;
  const lines = useMemo(() => text.split('\n').length, [text]);

  async function save(): Promise<void> {
    if (!snapshot || busy || !dirty) return;
    setError(null);
    setBusy(true);
    const res = await store.saveRawConfig(text, snapshot.revision);
    setBusy(false);
    if (res.ok) onClose();
    // 校验不过就把服务端原话留在编辑器里：文件没被改，改完再点一次就行
    else setError(res.message ?? '写入失败');
  }

  async function close(): Promise<void> {
    if (busy && snapshot) return;
    if (!dirty || await store.confirmDialog({
      title: '关掉原始配置编辑器',
      body: '改动还没写入文件，关掉就没了。确定关掉？',
      confirmLabel: '关掉',
      danger: true,
    })) onClose();
  }

  return (
    <Modal
      title="原始配置"
      sub={snapshot?.path || '~/.blockcell/config.json5'}
      width={720}
      onClose={() => void close()}
      footer={
        <>
          <span className="mono" style={{ fontSize: 9.5, color: 'var(--fg-3)' }}>
            {lines} 行{dirty ? ' · 有未保存改动' : ''}
          </span>
          <span className="spacer" />
          <button className="btn" disabled={!dirty || busy} onClick={() => setText(snapshot?.content ?? '')}>
            还原
          </button>
          <button className="btn" disabled={busy && !!snapshot} onClick={() => void close()}>
            关闭
          </button>
          <button className="btn primary" disabled={!dirty || busy || !app.live} onClick={() => void save()}>
            {busy ? '校验并写入…' : '校验并写入'}
          </button>
        </>
      }
    >
      {error && (
        <div className="load-error" style={{ marginBottom: 8 }}>
          <Icon name="i-shield" />
          <span className="le-txt">{error}</span>
        </div>
      )}
      {!snapshot && !error && <Busy label="读取 config.json5…" />}
      {snapshot && (
        <>
          <textarea
            className="raw-area"
            value={text}
            readOnly={busy}
            spellCheck={false}
            onChange={(e) => setText(e.target.value)}
          />
          <span className="hint">
            JSON5：可以写注释和尾逗号。写入前服务端会按启动流程校验一遍，不通过不会落盘，
            正在跑的进程也不受影响；要让改动生效得重启网关。
            注意这里显示的是<b>文件原文</b>，密钥是明文（上面的表单里才会显示成 <code>********</code>）。
          </span>
        </>
      )}
    </Modal>
  );
}
