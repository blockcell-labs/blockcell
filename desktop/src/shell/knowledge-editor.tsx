import { useEffect, useRef, useState } from 'react';
import { Markdown } from '../components/markdown';
import { MarkdownToolbar } from '../components/MarkdownToolbar';
import { library } from '../lib/knowledge';
import { store } from '../lib/store';

type Document = {text: string; revision: string};
type Version = {id:number; saved:number; size:number; preview:string};
type Draft = Document & {saved: string; writing?: Promise<void>; error?: string};
const pending = new Map<string, Draft>();

async function flush(agent: string, path: string, draft: Draft) {
  if (draft.writing) return draft.writing;
  const key = JSON.stringify([agent, path]);
  draft.error = '';
  draft.writing = (async () => {
    while (draft.saved !== draft.text) {
      const {text, revision} = draft;
      const result = await library<{revision:string}>(agent, 'save', {path, text, revision});
      draft.revision = result.revision;
      draft.saved = text;
    }
    pending.delete(key);
  })().catch(reason => {
    draft.error = String(reason);
    if (store.getSnapshot().agentId === agent) store.toast(`未保存 ${path}，已保留本次编辑`);
  }).finally(() => {draft.writing = undefined;});
  return draft.writing;
}

export function LibraryEditor({agent, path, line, jump, mode, startEditing, setDirty, stamp}: {
  jump:number;
  agent: string; path: string; line: number; mode: '编辑' | '分屏' | '预览'; startEditing: () => void; setDirty: (value: boolean) => void; stamp?: string;
}) {
  const editing = mode !== '预览';
  const key = JSON.stringify([agent, path]);
  const [draft, setDraft] = useState<Draft>();
  const [loadError, fail] = useState('');
  const [reload, refresh] = useState(0);
  const [versions, showVersions] = useState<Version[]>();
  const [busy, setBusy] = useState(false);
  useEffect(() => showVersions(undefined), [stamp, reload]);
  async function history(current:Draft, version?:Version) {
    if (busy || pending.has(key) || current.writing) return;
    if (!version && versions) return showVersions(undefined);
    setBusy(true);
    try {
      if (!version) {
        const result = await library<{entries:Version[];revision:string}>(agent,'versions',{path});
        if (result.revision !== current.revision) {refresh(value => value + 1); return;}
        if (!pending.has(key)) showVersions(result.entries);
      } else if (await store.confirmDialog({title:'恢复历史版本？',body:`${path} 将恢复到 ${new Date(version.saved).toLocaleString()}，当前内容会保留为历史版本。`,confirmLabel:'恢复版本',danger:true})) {
        if (!active.current || pending.has(key)) return;
        await library(agent,'restore_version',{path,id:version.id,revision:current.revision});
        setDraft(undefined); refresh(value => value + 1);
      }
    } catch (reason) {store.toast(String(reason));} finally {setBusy(false);}
  }
  const [, render] = useState(0);
  const preview = useRef<HTMLDivElement>(null);
  const area = useRef<HTMLTextAreaElement>(null);
  const timer = useRef<number | undefined>(undefined);
  const active = useRef(true);
  useEffect(() => {
    active.current = true;
    return () => {
      active.current = false;
      clearTimeout(timer.current);
      const current = pending.get(key);
      if (current && !current.error) void flush(agent, path, current);
    };
  }, [key]);
  useEffect(() => {
    const request = new AbortController();
    fail('');
    const current = pending.get(key);
    if (current) {
      setDraft(current); setDirty(true);
      void current.writing?.then(() => { if (!request.signal.aborted) {setDirty(pending.has(key)); render(value => value + 1);} });
    } else {
      library<Document>(agent, 'read', {path}, request.signal).then(result => {
        if (request.signal.aborted || pending.has(key)) return;
        setDraft({...result, saved:result.text}); setDirty(false);
      }).catch(reason => { if (!request.signal.aborted) fail(String(reason)); });
    }
    return () => request.abort();
  }, [key, reload, stamp]);
  useEffect(() => {
    if (!draft || line < 1) return;
    if (area.current) {
      const lines = draft.saved.split('\n').slice(0, line - 1);
      const position = line===1 ? 0 : lines.join('\n').length + 1;
      area.current.setSelectionRange(position, position);
      area.current.scrollTop = (line - 1) * parseFloat(getComputedStyle(area.current).lineHeight);
    } else {
      const container = preview.current;
      if (!container) return;
      const targets = Array.from(container.querySelectorAll<HTMLElement>('[data-source-line]'));
      const target = targets.reverse().find(item => Number(item.dataset.sourceLine)<=line) ?? targets.at(-1);
      if (!target) return;
      target.scrollIntoView({block:'center'});
      target.classList.add('kb-highlight');
      const clear = () => target.classList.remove('kb-highlight');
      const timeout = window.setTimeout(clear,2000);
      return () => {clearTimeout(timeout); clear();};
    }
  }, [draft, editing, line, jump]);
  async function save() {
    if (!draft) return;
    clearTimeout(timer.current);
    const writing = flush(agent, path, draft);
    render(value => value + 1);
    await writing;
    if (active.current) { setDirty(pending.has(key)); render(value => value + 1); }
  }
  if (loadError) return <p role="alert">{loadError} <button className="btn" onClick={() => refresh(value => value + 1)}>重新加载</button></p>;
  if (!draft) return <p>正在读取文档…</p>;
  const change = (text: string) => {
    if (draft.text === text) return;
    showVersions(undefined);
    draft.text = text;
    pending.set(key, draft); setDirty(true); render(value => value + 1);
    clearTimeout(timer.current);
    if (!draft.error) timer.current = window.setTimeout(save, 900);
  };
  return <>
    {draft.error && <div role="alert">{draft.error} <button className="btn" onClick={() => {
      pending.delete(key); setDraft(undefined); setDirty(false); refresh(value => value + 1);
    }}>放弃本次编辑并重新加载</button></div>}
    {editing && !busy && <MarkdownToolbar area={area} change={change} />}
    <div className={`kb-panes${mode === '分屏' ? ' split' : ''}`}>
    {editing && <textarea ref={area} readOnly={busy} aria-label="Markdown 正文" className="kb-editor" spellCheck={false} value={draft.text}
      placeholder="用 Markdown 记录内容…" onChange={event => change(event.target.value)} onKeyDown={event => {
        if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === 's') { event.preventDefault(); void save(); }
      }} />}
    {mode !== '编辑' && <div className="kb-preview" ref={preview}>{draft.text ? <Markdown text={draft.text} preview /> :
        editing ? <small>输入 Markdown 后在这里预览</small> : <button className="btn" onClick={startEditing}>开始编写</button>}</div>}
    </div>
    {versions && <div className="kb-versions">
      {!versions.length && <small>暂无历史版本，修改保存后将保留最近 20 版。</small>}
      {versions.map(version => <div key={version.id}><span>{new Date(version.saved).toLocaleString()} · {version.size} 字符<small>{version.preview}</small></span>
        <button className="btn" disabled={busy || pending.has(key)} onClick={() => history(draft,version)}>恢复此版</button></div>)}
    </div>}
    <footer><span>{draft.text.length.toLocaleString()} 字符 · Markdown</span>
      <button className="btn" disabled={busy || pending.has(key) || !!draft.writing} aria-expanded={!!versions} onClick={() => history(draft)}>历史版本</button>
      {draft.writing ? '保存中…' : pending.has(key) ? <button className="btn" onClick={save}>立即保存</button> : '已保存'}</footer>
  </>;
}
