import { useState } from 'react';
import { library } from '../lib/knowledge';
import { store } from '../lib/store';
import type { KnowledgeDraft } from '../lib/types';

const decisions = new WeakMap<KnowledgeDraft, string>();
const paths = new WeakMap<KnowledgeDraft, string>();

export function KnowledgeDraftCard({draft, disabled, saved, receipt, open}: {
  receipt?:{thread:string;turn:string;index:number}; open?:(path:string)=>void;
  draft: KnowledgeDraft; disabled?: boolean; saved?: (path: string) => void;
}) {
  const [path, setPath] = useState(paths.get(draft) ?? draft.path);
  function rename(value:string) { paths.set(draft,value); setPath(value); }
  const [pending, busy] = useState(false);
  const [error, fail] = useState('');
  const [decision, setDecision] = useState(decisions.get(draft) ?? draft.decision);
  function finish(label: string) {
    decisions.set(draft, label); setDecision(label);
  }
  async function apply(discard=false) {
    const agent = store.getSnapshot().agentId;
    busy(true); fail('');
    try {
      const target = draft.revision ? draft.path : path.trim();
      if (receipt) await library(agent,'decide_draft',{...receipt,path:target,decision:discard?'discard':'save'});
      else if (!discard) await library(agent, 'save', {path:target, text:draft.text, revision:draft.revision});
      if (discard) return finish('discarded');
      rename(target); finish('saved');
      if (store.getSnapshot().agentId === agent) saved?.(target);
    } catch (reason) { fail(reason instanceof Error ? reason.message : String(reason)); }
    finally { busy(false); }
  }
  if (decision) return <div className="kb-draft">{decision==='saved' ? (open ? <button className="local-link" onClick={() => open(path)}>已保存到知识库 · {path}</button> : `已保存到知识库 · ${path}`) : decision==='expired'?'草稿已过期':'已放弃保存'}</div>;
  return <div className="kb-draft">
    <strong>{draft.revision ? '修改文档 · 确认后替换原文' : '新建知识库文档'}</strong>
    {draft.revision ? <span>{draft.path}</span> : <input aria-label="知识库保存路径" disabled={pending} value={path} onChange={event => rename(event.target.value)} />}
    {draft.changes ? <><small>共 {draft.changes.length} 处修改</small>{draft.changes.map((change,index) => <pre className="kb-diff" key={index}><del>{change.before}</del><ins>{change.after}</ins></pre>)}</> : draft.before === undefined ? <pre>{draft.text}</pre> : <pre className="kb-diff">
      <del>{draft.before}</del><ins>{draft.after ?? draft.text}</ins>
    </pre>}
    <small>{receipt?'待确认草稿保留 30 天，确认后才写入文档。':'草稿尚未保存，问答历史不保留草稿。'}</small>
    {error && <span role="alert">{error}</span>}
    <div><button className="btn" disabled={pending} onClick={() => apply(true)}>放弃</button>
      <button className="btn primary" disabled={pending || disabled || !path.trim()} onClick={() => apply()}>{pending ? '处理中…' : draft.revision ? '确认修改' : '确认新建'}</button></div>
  </div>;
}
