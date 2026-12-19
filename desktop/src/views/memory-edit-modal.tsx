import { useEffect, useRef, useState } from 'react';
import { Busy, Modal } from '../components/ui';
import { API, type MarkdownDocument } from '../lib/api';
import { memoryDraft, memoryText } from '../lib/memory-quality';
import { store } from '../lib/store';

export type MemoryKind = 'profile' | 'memory';

export function MemoryEditModal({ kind, agent, onClose }: { kind: MemoryKind; agent: string; onClose: () => void }) {
  const profile = kind === 'profile';
  const path = profile ? 'USER.md' : 'memory/MEMORY.md';
  const title = profile ? '用户画像' : '长期记忆';
  const [base, setBase] = useState<MarkdownDocument>();
  const [text, setText] = useState('');
  const [error, setError] = useState('');
  const [saving, setSaving] = useState(false);
  const [revision, setRevision] = useState(0);
  const active = useRef(false);
  const initial = memoryText(base?.content ?? '');
  const dirty = Boolean(base && text !== initial);
  const limit = base?.limit ?? 0;
  const draft = memoryDraft(text, base?.content ?? '');
  const used = Array.from(memoryText(draft)).length;
  const reducing = used > limit && used < Array.from(initial).length;
  const disabled = !dirty || saving || (used > limit && !reducing);

  useEffect(() => {
    let cancelled = false;
    active.current = true;
    API.markdown(agent, { path, action: 'read' }).then(result => {
      if (cancelled) return;
      if (result.status !== 'ok' || !result.limit || typeof result.content !== 'string' || typeof result.source !== 'string') {
        throw new Error(result.error || '无法读取记忆');
      }
      setBase(result);
      setText(memoryText(result.content));
    }).catch(reason => {
      if (!cancelled) setError(reason instanceof Error ? reason.message : String(reason));
    });
    return () => { cancelled = true; active.current = false; };
  }, [agent, path, revision]);

  async function discard() {
    return !dirty || await store.confirmDialog({ title: '放弃未保存的改动？', body: `对${title}的修改尚未保存。`, confirmLabel: '放弃更改', danger: true });
  }

  async function close() {
    if (!saving && await discard()) onClose();
  }

  async function reload() {
    if (saving || !await discard()) return;
    setBase(undefined);
    setError('');
    setRevision(value => value + 1);
  }

  async function save() {
    if (!base || disabled || store.getSnapshot().confirm) return;
    setSaving(true);
    setError('');
    try {
      const result = await API.markdown(agent, { action: 'save', path, content: draft,
        expected: base.exists ? base.source : undefined });
      if (result.status !== 'ok' || result.error) throw new Error(result.error || '保存失败，请重试');
      if (!active.current) return;
      store.refresh('memory');
      store.toast(`${title}已保存`);
      onClose();
    } catch (reason) {
      if (active.current) setError(reason instanceof Error ? reason.message : String(reason));
    } finally {
      if (active.current) setSaving(false);
    }
  }

  useEffect(() => {
    function shortcut(event: KeyboardEvent) {
      if (!event.isComposing && (event.metaKey || event.ctrlKey) && event.key.toLowerCase() === 's') {
        event.preventDefault();
        void save();
      }
    }
    function leave(event: BeforeUnloadEvent) {
      if (dirty) { event.preventDefault(); event.returnValue = true; }
    }
    window.addEventListener('keydown', shortcut);
    window.addEventListener('beforeunload', leave);
    return () => {
      window.removeEventListener('keydown', shortcut);
      window.removeEventListener('beforeunload', leave);
    };
  });

  return <Modal title={`编辑${title}`} width={profile ? 600 : 680} onClose={close} footer={<>
    <span className="spacer" />
    <button className="btn" disabled={saving} onClick={close}>取消</button>
    <button className="btn primary" title="⌘ / Ctrl + S" disabled={disabled} onClick={save}>{saving ? '保存中…' : '保存更改'}</button>
  </>}>
    <div className="field memory-edit">
      {!base && !error && <Busy label="正在读取记忆…" />}
      {base && <>
        <label htmlFor="memory-text">{profile ? '告诉 AI 你是谁，以及你希望它如何与你交流。' : '记录希望 AI 在未来对话中持续记住的重要事实和决策。'}</label>
        <textarea id="memory-text" autoFocus readOnly={saving} rows={profile ? 9 : 13} value={text}
          placeholder={profile ? '例如：请用中文回答，优先给出结论。' : '例如：项目只在 main 分支上开发。'}
          onChange={event => setText(event.target.value)} />
        <div className="memory-count"><span>每行一条{profile ? '偏好' : '记忆'}。永久遗忘请在单条记忆中操作。</span>
          <span>{used.toLocaleString()} / {limit.toLocaleString()} 字符</span></div>
        {used > limit && <span role="alert">已超出 {used - limit} 个字符，{reducing ? '可先保存本次精简，再继续整理。' : '请精简后保存。'}</span>}
        {used <= limit && used >= limit * 0.8 && <span role="status">{used >= limit * 0.9 ? '空间紧张，建议合并相似内容。' : '空间即将用完，建议精简。'}</span>}
      </>}
      {error && <div role="alert">{error} <button className="btn" disabled={saving} onClick={reload}>重新加载</button></div>}
    </div>
  </Modal>;
}
