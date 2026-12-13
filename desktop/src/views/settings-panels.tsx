/**
 * 设置页里三块「要读接口才知道内容」的面板，单独放一个文件免得 settings.tsx 过长：
 *  - ChannelPanel：通道启停 + 凭据字段编辑（PUT /v1/channels/:id）
 *  - PersonaPanel：AGENTS.md / SOUL.md / USER.md 的读写（/v1/persona/*）
 *  - RawConfigModal：原始 config.json5 文本编辑（/v1/config/raw）
 *
 * 三块都遵守同一条约定：网关的写接口失败也返回 HTTP 200，所以只认 `status`，
 * 失败时把 message 原样显示出来，并且**不关掉编辑器**（用户改的文本不能丢）。
 */
import { useCallback, useEffect, useMemo, useState } from 'react';
import { Icon } from '../components/icons';
import { SettingRow, Switch } from '../components/fields';
import { Busy, Modal } from '../components/ui';
import { API } from '../lib/api';
import type { ChannelInfo, PersonaFile, RawConfigResponse } from '../lib/api';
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

const PERSONA_HINT: Record<string, string> = {
  'AGENTS.md': '项目约定：写清这个工作区的规矩，每轮都会进系统提示词',
  'SOUL.md': '智能体的性格与边界',
  'USER.md': '关于你：称呼、习惯、正在做的事',
};

/**
 * 人格文件面板。
 * 网关只允许这三个名字（`PERSONA_FILES`），写的是**工作区根目录**下的文件，
 * 不是 ~/.blockcell —— 换工作区就是另一套人格。
 */
export function PersonaPanel() {
  const app = useApp();
  const [files, setFiles] = useState<PersonaFile[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [active, setActive] = useState<string | null>(null);
  const [text, setText] = useState('');

  const load = useCallback(async () => {
    try {
      const res = await API.personaFiles();
      setFiles(res.files ?? []);
      setError(null);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
  }, []);

  useEffect(() => {
    if (!app.live) return;
    void load();
  }, [app.live, load]);

  const current = files?.find((f) => f.name === active) ?? null;
  const dirty = Boolean(current && text !== current.content);
  const pending = current ? app.pending[`persona:save:${current.name}`] : false;

  function pick(file: PersonaFile): void {
    if (dirty) {
      void store
        .confirmDialog({
          title: '切换文件',
          body: `${current?.name ?? '当前文件'}的改动还没保存，切走会丢掉。继续？`,
          confirmLabel: '切走',
          danger: true,
        })
        .then((ok) => {
          if (!ok) return;
          setActive(file.name);
          setText(file.content);
        });
      return;
    }
    setActive(file.name);
    setText(file.content);
  }

  async function save(): Promise<void> {
    if (!current) return;
    const ok = await store.savePersona(current.name, text);
    if (ok) {
      await load();
      setFiles((prev) =>
        prev ? prev.map((f) => (f.name === current.name ? { ...f, content: text, size: text.length } : f)) : prev,
      );
    }
  }

  return (
    <div className="panel" id="set-persona">
      <div className="panel-head">
        <b>人格文件</b>
        <span>{files ? `工作区根目录 · ${files.filter((f) => f.exists).length}/${files.length} 个已存在` : '读取中…'}</span>
      </div>
      <div className="panel-body" style={{ paddingTop: 2 }}>
        {error && <div className="tl-empty">人格文件读取失败：{error}</div>}
        {!files && !error && <div className="tl-empty">正在读取 /v1/persona/files…</div>}

        {files?.map((file) => (
          <SettingRow
            key={file.name}
            title={file.name}
            desc={
              file.exists
                ? `${PERSONA_HINT[file.name] ?? ''} · ${formatSize(file.size)}`
                : '文件还不存在，写一次就会创建'
            }
            right={
              <button
                className={`btn${active === file.name ? '' : ' ghost'}`}
                onClick={() => (active === file.name ? setActive(null) : pick(file))}
              >
                {active === file.name ? '收起' : file.exists ? '编辑' : '新建'}
              </button>
            }
          />
        ))}

        {current && (
          <div className="persona-editor">
            <div className="pe-head">
              <span className="mono">{current.name}</span>
              {dirty && (
                <span className="pill wait" style={{ height: 17, fontSize: 9 }}>
                  未保存
                </span>
              )}
              <span className="spacer" />
              <span className="hint">{text.length} 字符</span>
            </div>
            <textarea
              className="pe-area"
              value={text}
              spellCheck={false}
              placeholder={`# ${current.name}\n\n…`}
              onChange={(e) => setText(e.target.value)}
            />
            <div className="pe-acts">
              <span className="hint">保存后下一轮对话即生效，不用重启网关。</span>
              <span className="spacer" />
              <button
                className="btn"
                disabled={!dirty || pending}
                onClick={() => {
                  setText(current.content);
                }}
              >
                还原
              </button>
              <button className="btn primary" disabled={!dirty || pending || !app.live} onClick={() => void save()}>
                {pending ? '保存中…' : '保存'}
              </button>
            </div>
          </div>
        )}
      </div>
    </div>
  );
}

function formatSize(size: number): string {
  if (!size) return '0 B';
  if (size < 1024) return `${size} B`;
  return `${(size / 1024).toFixed(1)} KB`;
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
