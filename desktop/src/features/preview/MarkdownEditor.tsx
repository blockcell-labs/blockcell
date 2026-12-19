import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import { basicSetup } from 'codemirror';
import { EditorState } from '@codemirror/state';
import { EditorView } from '@codemirror/view';
import { Markdown } from '../../components/markdown';
import { API, type MarkdownDocument } from '../../lib/api';
import { store } from '../../lib/store';
import { memoryText } from '../../lib/memory-quality';

type Mode = 'content' | 'source';

function CodeArea({ initial, change }: { initial: string; change: (text: string) => void }) {
  const parent = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const view = new EditorView({ parent: parent.current!, doc: initial, extensions: [
      basicSetup, EditorView.lineWrapping,
      EditorView.contentAttributes.of({ 'aria-label': 'Markdown 正文', spellcheck: 'false' }),
      initial.includes('\r\n') ? EditorState.lineSeparator.of('\r\n') : [],
      EditorView.updateListener.of(update => { if (update.docChanged) change(update.state.sliceDoc()); }),
    ] });
    view.focus();
    return () => view.destroy();
  }, []);
  return <div ref={parent} className="workspace-code" />;
}

export default function MarkdownEditor({ agent, path }: { agent: string; path: string }) {
  const [base, setBase] = useState<MarkdownDocument>();
  const [mode, setMode] = useState<Mode>('content');
  const [preview, setPreview] = useState(false);
  const [text, setText] = useState('');
  const [version, setVersion] = useState(0);
  const [error, setError] = useState('');
  const [busy, setBusy] = useState(false);
  const generation = useRef(0);
  const dirty = Boolean(base && text !== base[mode]);
  const memory = base?.limit != null;
  const visible = mode === 'source' ? text.replace(/^(\s*(?:- )?)(?:\[(?:id|scope|source|updated|supersedes):[^\]\n]+\][ \t]*)+/gm, '$1')
    .replace(/[ \t]*<!-- migrated-from:[^\n]*? -->[ \t]*$/gm, '') : text;
  const used = Array.from(memory ? memoryText(visible) : visible).length;

  useLayoutEffect(() => {
    store.markdownStatus(busy && base ? 'busy' : dirty ? 'dirty' : null);
    return () => store.markdownStatus(null);
  }, [dirty, busy, base]);

  async function run(action: 'read' | 'save' | 'convert', next = mode) {
    if (busy || (action === 'save' && !dirty)) return;
    if (action === 'read' && dirty && !await store.confirmDialog({ title: '重新加载文件？', body: '将从磁盘读取最新内容，放弃当前未保存的改动。', confirmLabel: '重新加载', danger: true })) return;
    const request = ++generation.current;
    setBusy(true);
    setError('');
    try {
      const result = action === 'convert' && !dirty && base ? base : await API.markdown(agent, {
        path, action, ...(action !== 'read' && { content: text, raw: mode === 'source', expected: base?.exists ? base.source : undefined }),
      });
      if (request !== generation.current) return;
      if (result.error || result.status !== 'ok' || typeof result[next] !== 'string') throw new Error(result.error || '网关未确认文件内容');
      if (action !== 'convert') setBase(result);
      setMode(next);
      setPreview(false);
      setText(result[next]);
      if (action !== 'save' || result[next] !== text) setVersion(value => value + 1);
      if (action === 'save') {
        store.refresh('files');
        if (result.limit) store.refresh('memory');
        store.toast(result.limit ? '记忆已保存，后续对话将使用更新后的内容' : `${path} 已保存`);
      }
    } catch (reason) {
      if (request === generation.current) setError(reason instanceof Error ? reason.message : String(reason));
    } finally {
      if (request === generation.current) setBusy(false);
    }
  }

  useEffect(() => {
    void run('read');
    return () => { generation.current++; };
  }, [agent, path]);

  useEffect(() => {
    function save(event: KeyboardEvent) {
      if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === 's') {
        event.preventDefault();
        if (!store.getSnapshot().confirm) void run('save');
      }
    }
    function leave(event: BeforeUnloadEvent) {
      if (dirty) { event.preventDefault(); event.returnValue = true; }
    }
    window.addEventListener('keydown', save);
    window.addEventListener('beforeunload', leave);
    return () => { window.removeEventListener('keydown', save); window.removeEventListener('beforeunload', leave); };
  });

  function show(next: Mode) {
    if (mode === next) setPreview(false);
    else void run('convert', next);
  }

  return <div className="workspace-editor" aria-busy={busy}>
    {error && <div role="alert" className="workspace-notice">{error} <button className="btn" disabled={busy} onClick={() => void run('read')}>重新加载</button></div>}
    {!base && busy && <p className="workspace-notice">正在读取文件…</p>}
    {base && <>
      <div className="pv-tools">
        <button disabled={busy} aria-pressed={!preview && mode === 'content'} onClick={() => show('content')}>{memory ? '内容编辑' : '编辑'}</button>
        {memory && <button disabled={busy} aria-pressed={!preview && mode === 'source'} onClick={() => show('source')}>Markdown 源码</button>}
        <button disabled={busy} aria-pressed={preview} onClick={() => setPreview(true)}>预览</button>
        <span />
        <button disabled={busy} onClick={() => store.closeMarkdown()}>取消</button>
        <button className="btn primary" title="⌘ / Ctrl + S" disabled={busy || !dirty} onClick={() => void run('save')}>保存</button>
      </div>
      {!base.exists && <div className="workspace-notice">新文件 · 首次保存后创建</div>}
      {memory && <div className="workspace-notice">{mode === 'source' ? '管理标记由系统维护。请只修改正文。' : '每条记忆可用「- 」分行。删除正文不会永久遗忘，永久遗忘请在记忆页操作。'}</div>}
      <div className="workspace-draft" hidden={preview} inert={busy}>
        <CodeArea key={version} initial={text} change={setText} />
      </div>
      {preview && <div className="pv-scroll workspace-notice"><Markdown text={text} passive preview /></div>}
      <div className="pv-tools"><span role="status">{busy ? '处理中…' : dirty ? '● 未保存' : base.exists ? '已保存' : '尚未创建'}</span>
        {used.toLocaleString()}{base.limit ? ` / ${base.limit.toLocaleString()}` : ''} 字符</div>
    </>}
  </div>;
}
