import { useCallback, useEffect, useImperativeHandle, useLayoutEffect, useMemo, useRef, useState, type Ref } from 'react';
import { Icon, type IconName } from './icons';
import { store, useApp } from '../lib/store';
import { MENTIONS, SLASH_COMMANDS, type MentionItem } from '../lib/fixtures';
import type { ContextRef } from '../lib/types';
import { checkAttachments, uploadWorkspaceFile } from '../lib/attachments';

const KIND_ICON: Record<ContextRef['kind'], IconName> = {
  file: 'i-file',
  folder: 'i-folder',
  skill: 'i-skill',
  agent: 'i-cell',
};

interface MenuItem {
  id: string;
  icon: IconName;
  name: string;
  desc: string;
  ref?: ContextRef;
  insert?: string;
  action?: 'clear';
}

export interface ComposerHandle {
  focus(): void;
  append(text: string): void;
}

export function Composer({ ref }: { ref: Ref<ComposerHandle> }) {
  const app = useApp();
  const sendKey = app.enterSends ? '回车' : '⌘⏎';
  const draftKey = JSON.stringify([app.agentId, app.activeId]);
  const saved = store.drafts.get(draftKey);
  const [value, setValue] = useState(saved?.value ?? '');
  const [chips, setChips] = useState<ContextRef[]>(saved?.chips ?? []);
  const [planOnly, setPlanOnly] = useState(saved?.planOnly ?? false);
  useLayoutEffect(() => {
    if (value || chips.length) store.drafts.set(draftKey, { value, chips, planOnly });
    else store.drafts.delete(draftKey);
  }, [draftKey, value, chips, planOnly]);
  const [drag, setDrag] = useState(false);
  const [menu, setMenu] = useState<{ kind: '/' | '@'; query: string; index: number; tokenStart: number } | null>(
    null,
  );
  const areaRef = useRef<HTMLTextAreaElement>(null);
  const fileInput = useRef<HTMLInputElement>(null);
  const transfer = useRef<AbortController | null>(null);
  const [uploading, setUploading] = useState(false);
  useImperativeHandle(ref, () => ({
    focus: () => areaRef.current?.focus(),
    append(text) {
      if (transfer.current) return store.toast('请等待附件上传完成');
      setMenu(null);
      setValue(previous => previous ? `${previous}\n${text}` : text);
      areaRef.current?.focus();
    },
  }), []);
  useLayoutEffect(() => () => transfer.current?.abort(), []);
  const dragDepth = useRef(0);

  const items: MenuItem[] = useMemo(() => {
    if (!menu) return [];
    const q = menu.query.toLowerCase();
    if (menu.kind === '/') {
      return SLASH_COMMANDS.filter((c) => !q || c.name.includes(q) || c.desc.includes(q)).map((c) => ({
        id: c.cmd,
        icon: c.icon as IconName,
        name: c.name,
        desc: c.desc,
        insert: c.insert,
        action: c.action,
      }));
    }
    // 真实模式下引用真实存在的东西：工作区文件 + 已启用的技能；
    // 演示模式才用固定的示例条目
    const mentions: MentionItem[] = app.live
      ? [
          ...app.files
            .filter((f) => !f.isDir && f.path && !f.name.startsWith('.') && f.name.toLowerCase().includes(q))
            .slice(0, 8)
            .map((f) => ({
              id: `file-${f.path}`,
              kind: 'file' as const,
              icon: (f.type === 'sheet' ? 'i-sheet' : f.type === 'doc' ? 'i-doc' : 'i-code') as IconName,
              name: f.name,
              path: f.path,
              bytes: f.bytes,
              desc: `文件 · ${f.size}`,
            })),
          ...app.skills
            .filter((s) => s.status === 'on' && s.rawName)
            .slice(0, 6)
            .map((s) => ({
              id: `skill-${s.rawName}`,
              kind: 'skill' as const,
              icon: 'i-skill' as IconName,
              name: s.name,
              desc: '技能 · 已启用',
            })),
        ]
      : MENTIONS;
    return mentions
      .filter((m) => !q || m.name.toLowerCase().includes(q))
      .map((m) => ({
        id: m.id,
        icon: m.icon as IconName,
        name: m.name,
        desc: m.desc,
        ref: { id: m.id, name: m.name, kind: m.kind, icon: m.icon, path: m.path, bytes: m.bytes },
      }));
  }, [menu, app.live, app.files, app.skills]);

  // 真实模式下 @ 菜单需要工作区文件清单，进过一次文件页就有了；没有就顺手拉一次
  useEffect(() => {
    if (menu?.kind !== '@' || !app.live) return;
    if (app.loads.files.at === null) store.refresh('files');
    if (app.loads.skills.at === null) store.refresh('skills');
  }, [menu?.kind, app.live, app.loads.files.at, app.loads.skills.at]);

  // textarea 随内容长高，最多 140px
  useLayoutEffect(() => {
    const el = areaRef.current;
    if (!el) return;
    el.style.height = 'auto';
    el.style.height = `${Math.min(140, el.scrollHeight)}px`;
  }, [value, app.chatSize, app.inspector]);

  const detectMenu = useCallback((text: string, caret: number) => {
    const before = text.slice(0, caret);
    const match = /(^|\s)([/@])([^\s/]*)$/.exec(before);
    if (!match) {
      setMenu(null);
      return;
    }
    const kind = match[2] as '/' | '@';
    setMenu({
      kind,
      query: match[3],
      index: 0,
      tokenStart: before.length - match[3].length - 1,
    });
  }, []);

  // 深链：?menu=/ 或 ?menu=@ 直接展开内联菜单，便于演示与截图验收
  useEffect(() => {
    const menuParam = new URLSearchParams(location.search).get('menu');
    if (menuParam === '/' || menuParam === '@') {
      setMenu({ kind: menuParam, query: '', index: 0, tokenStart: 0 });
    }
  }, []);

  function applyItem(item: MenuItem) {
    if (!menu) return;
    const caret = areaRef.current?.selectionStart ?? value.length;
    const before = value.slice(0, menu.tokenStart);
    const after = value.slice(caret);
    const insert = item.insert ?? '';
    if (item.action === 'clear') {
      store.drafts.delete(draftKey);
      // 真的开一个新会话，而不是往正文里插一段文字
      setMenu(null);
      setValue('');
      setChips([]);
      store.newSession();
      store.toast('已开新会话，上一轮留在左侧列表里');
      return;
    }
    if (menu.kind === '@' && item.ref) {
      setChips((prev) => (prev.some((c) => c.id === item.ref!.id) ? prev : [...prev, item.ref!]));
      setValue(`${before}${after}`);
    } else {
      setValue(`${before}${insert}${after}`);
    }
    setMenu(null);
    requestAnimationFrame(() => {
      const position = before.length + insert.length;
      areaRef.current?.focus();
      areaRef.current?.setSelectionRange(position, position);
    });
  }

  async function submit() {
    if (transfer.current) return;
    const text = value.trim() || (chips.some(chip => chip.kind === 'file') ? '请查看附件。' : '');
    if (!text) return;
    const refs = [...chips];
    if (refs.some(chip => chip.localFile)) {
      if (app.conn !== 'ready') return store.toast('请在网关连接后发送附件');
      if (app.activeId !== 'new' && !app.messages[app.activeId]) return store.toast('请等待会话历史加载完成');
      const controller = new AbortController();
      transfer.current = controller;
      setUploading(true);
      setMenu(null);
      try {
        checkAttachments(refs);
        for (const [index, chip] of refs.entries()) {
          if (!chip.localFile) continue;
          const path = await uploadWorkspaceFile(chip.localFile, `media/${crypto.randomUUID()}`, app.agentId, controller.signal);
          if (controller.signal.aborted) return;
          const uploaded = { ...chip, localFile: undefined, path };
          refs[index] = uploaded;
          setChips(previous => previous.map(item => item.id === chip.id ? uploaded : item));
        }
        const current = store.getSnapshot();
        if (current.agentId !== app.agentId || current.activeId !== app.activeId || current.view !== 'chat') return;
      } catch (error) {
        if (!controller.signal.aborted) store.toast(`附件未发送：${error instanceof Error ? error.message : String(error)}`);
        return;
      } finally {
        transfer.current = null;
        if (!controller.signal.aborted) setUploading(false);
      }
    }
    if (!store.send(planOnly ? `先给计划，不要执行：${text}` : text, refs)) return;
    store.drafts.delete(draftKey);
    setValue('');
    setChips([]);
    setMenu(null);
  }

  function onKeyDown(e: React.KeyboardEvent<HTMLTextAreaElement>) {
    if (e.nativeEvent.isComposing || e.nativeEvent.keyCode === 229) return;
    if (menu && e.key === 'Escape') {
      e.preventDefault();
      setMenu(null);
      return;
    }
    if (menu && items.length > 0) {
      if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
        e.preventDefault();
        const next = (menu.index + (e.key === 'ArrowDown' ? 1 : -1) + items.length) % items.length;
        setMenu({ ...menu, index: next });
        return;
      }
      if ((e.key === 'Enter' && !e.shiftKey) || e.key === 'Tab') {
        e.preventDefault();
        applyItem(items[menu.index] ?? items[0]);
        return;
      }
    }
    if (e.key === 'Enter' && !e.shiftKey && !e.altKey && (e.metaKey || e.ctrlKey || app.enterSends)) {
      e.preventDefault();
      if (!e.repeat) void submit();
      return;
    }
    if (e.key === 'Escape' && app.running) {
      e.preventDefault();
      store.stop();
    }
  }

  function addFiles(files: FileList | File[]) {
    if (transfer.current) return;
    if (!app.live) return store.toast('演示模式不读取本地附件');
    const next: ContextRef[] = Array.from(files, file => ({
      id: crypto.randomUUID(), name: file.name, kind: 'file', icon: 'i-file', localFile: file, bytes: file.size,
    }));
    try {
      checkAttachments([...chips, ...next]);
      setChips([...chips, ...next]);
      setMenu(null);
    } catch (error) {
      store.toast(error instanceof Error ? error.message : String(error));
    }
  }

  return (
    <div
      className={`composer-wrap${drag ? ' drag' : ''}`}
      onDragEnter={(e) => {
        e.preventDefault();
        dragDepth.current += 1;
        setDrag(true);
      }}
      onDragOver={(e) => e.preventDefault()}
      onDragLeave={(e) => {
        e.preventDefault();
        dragDepth.current -= 1;
        if (dragDepth.current <= 0) setDrag(false);
      }}
      onDrop={(e) => {
        e.preventDefault();
        dragDepth.current = 0;
        setDrag(false);
        if (e.dataTransfer.files.length) addFiles(e.dataTransfer.files);
      }}
    >
      <div className="drop-hint">
        <Icon name="i-clip" />
        松开添加附件，发送时上传到当前智能体工作区
      </div>

      {menu && (
        <div className="cmenu show">
          <div className="cmenu-head">
            {menu.kind === '/' ? '指令模板 · ↑↓ 选择 · ⏎ 插入' : '引用上下文 · 文件 / 技能 / 智能体'}
          </div>
          <div className="cmenu-list">
            {items.length === 0 && <div className="p-empty">没有匹配项</div>}
            {items.map((item, i) => (
              <button
                key={item.id}
                className={`cm-item${i === menu.index ? ' sel' : ''}`}
                onMouseEnter={() => setMenu({ ...menu, index: i })}
                onClick={() => applyItem(item)}
              >
                <Icon name={item.icon} />
                <span className="cm-name">{item.name}</span>
                <span className="cm-desc">{item.desc}</span>
              </button>
            ))}
          </div>
          <div className="cmenu-foot">Esc 关闭 · 输入关键字过滤</div>
        </div>
      )}

      <form
        className="composer"
        onSubmit={(e) => {
          e.preventDefault();
          submit();
        }}
      >
        <div className={`ctx-chips${chips.length ? ' has' : ''}`}>
          {chips.map((chip) => (
            <span className="ctx-chip" key={chip.id} title={chip.path ?? chip.name}>
              <Icon name={KIND_ICON[chip.kind]} />
              <span>{chip.name}</span>
              {chip.localFile && <small>{uploading ? '上传中' : '发送时上传'}</small>}
              <button type="button" disabled={uploading} aria-label={`移除 ${chip.name}`} onClick={() => setChips((prev) => prev.filter((c) => c.id !== chip.id))}>
                <Icon name="i-x" />
              </button>
            </span>
          ))}
        </div>

        <textarea
          ref={areaRef}
          readOnly={uploading}
          onPaste={event => {
            if (!event.clipboardData.files.length) return;
            event.preventDefault();
            addFiles(event.clipboardData.files);
          }}
          value={value}
          rows={2}
          aria-label="消息输入框"
          placeholder={`描述任务，或拖入文件…（/ 指令，@ 引用，${sendKey}发送${app.enterSends ? '，Shift+回车换行' : ''}）`}
          onChange={(e) => {
            setValue(e.target.value);
            detectMenu(e.target.value, e.target.selectionStart ?? 0);
          }}
          onKeyDown={onKeyDown}
          onKeyUp={(e) => {
            if (['ArrowLeft', 'ArrowRight', 'Home', 'End'].includes(e.key)) {
              detectMenu(value, e.currentTarget.selectionStart ?? 0);
            }
          }}
          onBlur={() => window.setTimeout(() => setMenu(null), 120)}
        />

        <div className="composer-bar">
          <input type="file" multiple hidden ref={fileInput} onChange={event => {
            if (event.target.files?.length) addFiles(event.target.files);
            event.target.value = '';
          }} />
          <button type="button" className="chip-btn" aria-label="选择附件" title="选择附件 · 发送时上传，每个最多 10 MiB"
            disabled={!app.live || uploading} onClick={() => fileInput.current?.click()}>
            <Icon name="i-clip" />
          </button>
          <button
            type="button"
            className="chip-btn"
            title="添加上下文"
            disabled={uploading}
            onClick={() => {
              const area = areaRef.current!;
              area.focus();
              setMenu({ kind: '@', query: '', index: 0, tokenStart: area.selectionStart });
            }}
          >
            <Icon name="i-plus" />
          </button>

          <div className="seg">
            {(
              [
                [false, '执行'],
                [true, '只出计划'],
              ] as const
            ).map(([id, label]) => (
              <button
                key={label}
                disabled={uploading}
                type="button"
                className={planOnly === id ? 'on' : ''}
                aria-pressed={planOnly === id}
                onClick={() => setPlanOnly(id)}
                title={
                  id
                    ? '只出计划不执行工具：正文会带上「先给计划，不要执行」'
                    : '正常执行，每一步都按准入链判断'
                }
              >
                {label}
              </button>
            ))}
          </div>

          <button
            type="button"
            className="chip-btn model-link"
            title={`模型设置：${store.modelLabel}`}
            onClick={() => {
              // 会话级换模型网关不支持（model 来自 config），所以直接把路铺到能改的地方
              store.setView('settings');
              store.setFilter('settings', 'model');
            }}
          >
            <Icon name="i-cpu" />
            <span>{store.modelLabel}</span>
            <Icon name="i-chev-d" style={{ width: 11, height: 11 }} />
          </button>

          <span className={`queue-chip${app.queued ? ' show' : ''}`}>已排队 {app.queued}</span>

          <span className="spacer" />

          <label className={`chip-btn permission-mode${store.fullAccess ? ' full' : ''}`}
            title={store.fullAccess ? '当前会话免逐项审批，切换为默认权限即可撤销' : '按网关策略确认敏感操作'}>
            <Icon name="i-shield" />
            {store.permissionLabel}
            <Icon name="i-chev-d" />
            <select aria-label="会话权限" value={store.fullAccess ? 'full_access' : 'default'}
              disabled={!app.live || app.conn !== 'ready' || store.permissionBusy}
              onChange={event => void store.setFullAccess(event.target.value === 'full_access')}>
              <option value="default">默认权限</option>
              <option value="full_access">完全访问</option>
            </select>
          </label>

          {app.running ? (
            <>
              <button
                type="button"
                className="chip-btn"
                title={`排队发送，当前任务结束后自动执行 · ${sendKey}`}
                disabled={uploading}
                onClick={submit}
              >
                <Icon name="i-send" />
                排队
              </button>
              <button type="button" className="send stop" title="停止生成 ⌘." onClick={() => store.stop()}>
                <Icon name="i-stop" />
              </button>
            </>
          ) : (
            <button type="submit" className="send" title={`发送 ${sendKey}`} disabled={uploading}>
              <Icon name="i-send" />
            </button>
          )}
        </div>
      </form>
    </div>
  );
}
