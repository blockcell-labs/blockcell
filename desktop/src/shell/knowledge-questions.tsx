import { useEffect, useMemo, useRef, useState } from 'react';
import { useConversationWindow } from '../features/conversation/window';
import { useHistoryPages } from '../features/conversation/pages';
import { Icon } from '../components/icons';
import { CitationLinks, Markdown } from '../components/markdown';
import { Dropdown } from '../components/Dropdown';
import { KnowledgeDraftCard } from '../components/knowledge-draft';
import { RunElapsed } from '../components/run-elapsed';
import { library, type Entry } from '../lib/knowledge';
import { copyText } from '../lib/clipboard';
import { API, streamJson } from '../lib/api';
import { store, useApp } from '../lib/store';
import type { KnowledgeDraft, KnowledgeSource, ModelSelection } from '../lib/types';
import { leaf } from './knowledge-dialog';

type Scope = {kind:'file'|'folder'|'all'; path?:string};
type Answer = {id?:string; answer:string; sources:KnowledgeSource[]; drafts?:KnowledgeDraft[]; unsaved?:boolean};
type Turn = Answer & {id:string; question:string; route?:ModelSelection; scope?:Scope};
type Thread = {id:string; title:string; cursor?:string};
type Page<T> = {entries:T[];more?:boolean};
type Event = {type:'done'; result:Answer} | {type:'delta'; text:string} | {type:'tool'; name:string; detail:string} |
  {type:'tool_result';name:string;detail:string;ok:boolean;summary:string} | {type:'error'; message:string} | {type:'thinking'|'search'|'fallback'};
const stages:Record<string,string> = {knowledge_list:'正在查看目录',knowledge_search:'正在搜索',knowledge_read:'正在阅读',knowledge_save:'正在整理草稿',knowledge_edit:'正在修改片段'};
const routeKey = (route:ModelSelection) => JSON.stringify([route.provider,route.model]);
const scopeKey = (scope:Scope) => JSON.stringify([scope.kind,scope.path]);
const scopeName = (scope:Scope) => scope.kind==='all'?'整个知识库':scope.kind==='folder'?`${scope.path} 及子目录`:leaf(scope.path!);
const selectedScope = (path:string,folder:string):Scope => path ? {kind:'file',path} : folder ? {kind:'folder',path:folder} : {kind:'all'};

function UserQuestion({question,scope}: Pick<Turn,'question'|'scope'>) {
  return <div className="kb-user" aria-label="我的问题">
    {scope && <small title={scope.path}>{scope.path ?? '整个知识库'}</small>}
    <div className="kb-user-bubble">{question}</div>
  </div>;
}

function References({sources,open}: {sources:KnowledgeSource[]; open:(path:string,line:number)=>void}) {
  const [expanded,toggle] = useState(false);
  const cited = sources.filter(item => item.cited);
  const limit = Math.min(3,cited.length || sources.length);
  if (!sources.length) return null;
  return <div className="kb-sources">
    <span>{cited.length ? `引用资料 · ${cited.length}` : `检索资料 · ${sources.length}`}</span>
    {(expanded ? sources : sources.slice(0,limit)).map((source,index) => {
      const label = `${source.path}${source.title ? ` · ${source.title}` : source.line > 1 ? ` · 第 ${source.line} 行` : ''}`;
      return <button className="kb-source" key={index} title={label} onClick={() => open(source.path,source.line)}>
        <Icon name="i-book" /><span>{source.number && `[${source.number}] `}{label}{cited.length>0 && !source.cited && ' · 其他检索'}</span>
      </button>;
    })}
    {sources.length > limit && <button className="kb-source-toggle" aria-expanded={expanded} onClick={() => toggle(!expanded)}>
      <Icon name="i-chev-d" />{expanded ? '收起' : `展开其余 ${sources.length-limit} 条`}
    </button>}
  </div>;
}

export function Questions({path, folder, close, dirty, open, saved,entries,saveAnswer,visible}: {
  entries:Entry[]; saveAnswer:(text:string)=>void; visible:boolean;
  path:string; folder:string; close:()=>void; dirty:boolean;
  open:(path:string, line:number)=>void; saved:(path:string)=>void;
}) {
  const {agentId, live} = useApp();
  const [turns, setTurns] = useState<Turn[]>([]);
  const [threads, list] = useState<Thread[]>([]);
  const [moreThreads, setMoreThreads] = useState(false);
  const [olderIds, setOlderIds] = useState<string[]>([]);
  const [filter,search] = useState('');
  const [searching,showSearch] = useState(false);
  const inputs = useRef(new Map<string,string>());
  const [routesReady,setReady] = useState(false);
  const [thread, switchThread] = useState<string>(() => crypto.randomUUID());
  const [loading,load] = useState(true);
  const [routes,setRoutes] = useState<ModelSelection[]>([]);
  const [model,selectModel] = useState<ModelSelection>();
  const [stage,setStage] = useState('');
  const [partial,stream] = useState('');
  const historyRequest = useRef<AbortController | null>(null);
  const [question, type] = useState('');
  const [pending, setPending] = useState<Pick<Turn,'question'|'scope'> & {since:number}>();
  const [activity, setActivity] = useState<string[]>([]);
  const [error, fail] = useState('');
  const request = useRef<AbortController | null>(null);
  const [scope,choose] = useState<Scope>(()=>selectedScope(path,folder));
  const scopes = new Map<string,Scope>();
  for (const item of [scope,selectedScope(path,folder),selectedScope('',folder),{kind:'all'} as Scope]) scopes.set(scopeKey(item),item);
  const missing = scope.kind!=='all' && !entries.some(entry=>entry.path===scope.path && entry.folder===(scope.kind==='folder'));
  const unavailable = model && routesReady && !routes.some(route=>routeKey(route)===routeKey(model));
  const identity = useMemo(() => ({thread,agentId}), [thread,agentId]);
  const history = useConversationWindow(olderIds.length + turns.length, identity, visible);
  const page = useHistoryPages<Turn>(visible ? identity : undefined, history, visible ? olderIds.length : 0, 15, async (start,end,signal) => {
    const before = (BigInt(olderIds[end-1])+1n).toString();
    const result = await library<Page<Turn>>(agentId,'thread',{thread,before,limit:end-start},signal);
    if (result.entries.some((turn,index)=>turn.id !== olderIds[start+index])) throw new Error('问答历史已变化');
    return result.entries;
  });
  useEffect(() => {
    let count = 0;
    while (count < turns.length-20 && !turns[count].unsaved && /^\d+$/.test(turns[count].id)) count++;
    if (!count) return;
    setOlderIds(previous => previous.concat(turns.slice(0,count).map(turn=>turn.id)));
    setTurns(previous => previous.slice(count));
  }, [turns]);
  function resume() { history.jump(-1); }
  const listRequest = useRef<AbortController|null>(null);
  async function fetchThreads(query:string,before?:string) {
    listRequest.current?.abort();
    const controller = new AbortController(); listRequest.current=controller;
    try {
      const result=await library<Page<Thread>>(agentId,'threads',{query,before},controller.signal);
      if (controller.signal.aborted) return;
      list(previous=>before?[...previous,...result.entries]:result.entries);setMoreThreads(!!result.more);
      return result.entries;
    } catch (reason) {if (!controller.signal.aborted) fail(String(reason));}
  }
  useEffect(()=>{
    if (!searching) return;
    const timer=window.setTimeout(()=>void fetchThreads(filter),250);
    return ()=>clearTimeout(timer);
  },[filter,searching]);
  async function restore(id?:string) {
    historyRequest.current?.abort();
    const controller = new AbortController();
    historyRequest.current = controller;
    load(true); fail('');
    try {
      if (!id) {
        const result = await fetchThreads('');
        if (controller.signal.aborted) return;
        id = result?.[0]?.id;
      }
      if (!id) return;
      const {entries,older} = await library<Page<Turn> & {older?:string[]}>(agentId,'thread',{thread:id,index:true,limit:20},controller.signal);
      if (controller.signal.aborted) return;
      inputs.current.set(thread,question);
      const last=entries.at(-1);
      if (!last?.scope) throw new Error('问答记录缺少引用范围，请新建问答');
      choose(last.scope);setOlderIds(older ?? []);resume();
      switchThread(id); setTurns(entries); type(inputs.current.get(id) ?? ''); selectModel(last.route ?? undefined);
    } catch (reason) { if (!controller.signal.aborted) fail(String(reason)); }
    finally { if (!controller.signal.aborted) load(false); }
  }
  useEffect(() => {
    let active = true;
    void restore();
    API.poolStatus(agentId).then(pool => {
      if (active && pool.model_selection) {setRoutes([...new Map(pool.selection_entries.map(item => [routeKey(item),{provider:item.provider,model:item.model}])).values()]);setReady(true);}
    }).catch(() => {});
    return () => {active = false; listRequest.current?.abort(); historyRequest.current?.abort(); request.current?.abort();};
  },[agentId]);
  function fresh() { inputs.current.set(thread,question); choose(selectedScope(path,folder)); resume(); setOlderIds([]);switchThread(crypto.randomUUID()); setTurns([]); type(''); fail(''); }
  async function clear() {
    if (!await store.confirmDialog({title:'删除这次问答？',body:'仅删除本次问答历史，不影响知识库文档。',confirmLabel:'删除',danger:true})) return;
    load(true);
    try {
      await library(agentId,'delete_thread',{thread});
      list(previous => previous.filter(item => item.id !== thread)); fresh(); inputs.current.delete(thread);
    } catch (reason) {fail(String(reason));} finally {load(false);}
  }
  const disabled = !live || loading || dirty || missing || !!unavailable || !!pending;
  async function ask(input=question) {
    if (disabled || request.current || !input.trim()) return;
    const controller = new AbortController();
    request.current = controller;
    const text = input.trim();
    resume();
    setPending({question:text,scope,since:Date.now()}); type(''); fail(''); stream(''); setStage('正在检索资料');
    function log(entry:string) {
      setActivity(previous => [...previous,entry].slice(-7));
    }
    try {
      let answer:Answer | undefined;
      await streamJson(`/v1/knowledge/documents?agent=${encodeURIComponent(agentId)}`,{
        method:'POST',body:{action:'ask',scope,thread,question:text,model_selection:model},signal:controller.signal,timeoutMs:195000,
      },raw => {
        const event = raw as Event;
        if (controller.signal.aborted) return;
        if (event.type === 'error') throw new Error(event.message);
        if (event.type === 'search') log(scope.kind === 'file' ? `读取 ${scope.path}` : `检索 ${scope.path ?? '整个知识库'}`);
        if (event.type === 'thinking') { stream(''); setStage('思考中'); }
        if (event.type === 'fallback') log('当前模型不可用，正在切换备用模型');
        if (event.type === 'tool') {
          const label = stages[event.name] ?? '正在处理';
          const detail = event.detail || scope.path || '整个知识库';
          stream(''); setStage(label);
          log(`◌ ${label.replace(/^正在/,'')} ${event.name === 'knowledge_search' ? `「${detail}」` : detail}`);
        }
        if (event.type === 'tool_result') {
          const label=(stages[event.name] ?? '正在处理').replace(/^正在/,'');
          const detail=event.detail || scope.path || '整个知识库';
          const entry=`${label} ${event.name==='knowledge_search'?`「${detail}」`:detail}`;
          setActivity(previous=>{
            const index=previous.lastIndexOf(`◌ ${entry}`);
            const next=[...previous]; next[index<0?next.length:index]=`${event.ok?'✓':'!'} ${entry} · ${event.summary}`;
            return next.slice(-7);
          });
        }
        if (event.type === 'delta') { stream(previous => previous+event.text); setStage('正在生成回复'); }
        if (event.type === 'done') answer = event.result;
      });
      if (controller.signal.aborted) return;
      if (!answer) throw new Error('问答连接中断，请重试');
      const result:Answer = answer;
      setTurns(previous => [...previous,{...result, question:text, id:result.id ?? crypto.randomUUID(),route:model,scope}]);
      if (result.unsaved) fail('回答已生成，但历史保存失败');
      else list(previous => [previous.find(item => item.id === thread) ?? {id:thread,title:text.slice(0,48),cursor:result.id},...previous.filter(item => item.id !== thread)]);
    } catch (reason) {
      if (!controller.signal.aborted) {
        fail(reason instanceof Error ? reason.message : String(reason)); type(text);
      }
    } finally {
      if (request.current === controller) { request.current = null; setPending(undefined); setActivity([]); stream(''); }
    }
  }
  if (!visible) return null;
  const renderTurn = (turn:Turn) => <article key={turn.id}>
        <UserQuestion question={turn.question} scope={turn.scope} />
        <div className="kb-reply" aria-label="知识库回复">
          {turn.answer && <CitationLinks.Provider value={new Map(turn.sources.flatMap(source=>source.number ? [[source.number,()=>open(source.path,source.line)] as const] : []))}>
            <Markdown text={turn.answer} />
          </CitationLinks.Provider>}
          <References sources={turn.sources} open={open} />
          {turn.drafts?.map((draft,index) => <KnowledgeDraftCard key={index} disabled={dirty || !!pending} draft={draft} saved={saved} open={target=>open(target,1)}
            receipt={!turn.unsaved && /^\d+$/.test(turn.id)?{thread,turn:turn.id,index}:undefined} />)}
          <div className="kb-turn-actions">
            {turn.answer && <><button aria-label="复制回答" data-tip="复制回答" onClick={()=>copyText(turn.answer,'回答')}><Icon name="i-copy" /></button>
              <button aria-label="保存回答到知识库" data-tip="保存回答到知识库" disabled={dirty} onClick={()=>saveAnswer(turn.answer)}><Icon name="i-book" /></button></>}
            {turn===turns.at(-1) && turn.scope && scopeKey(turn.scope)===scopeKey(scope) && <button aria-label="重新提问" data-tip="重新提问" disabled={disabled || !!question} onClick={()=>ask(turn.question)}><Icon name="i-refresh" /></button>}
          </div>
        </div>
      </article>;
  return <aside className="kb-ask">
    <header><strong>知识库问答</strong>
      <button className="icon-btn" aria-label="搜索问答历史" data-tip="搜索问答历史" disabled={loading || !!pending} onClick={()=>{
        if (searching) {search(''); void fetchThreads('');} showSearch(!searching);
      }}><Icon name="i-search" /></button>
      <button className="icon-btn" aria-label="新建问答" data-tip="新建问答" disabled={!!pending || loading} onClick={fresh}><Icon name="i-plus" /></button>
      <button className="icon-btn" aria-label="删除当前问答" data-tip="删除当前问答" disabled={!!pending || loading || !turns.length} onClick={clear}><Icon name="i-trash" /></button>
      <button className="icon-btn" aria-label="关闭问答" data-tip={pending?'收起问答，继续生成':'收起问答'} onClick={close}><Icon name="i-x" /></button>
    </header>
    <div className="kb-history">
      {searching && <input autoFocus aria-label="搜索历史内容" placeholder="搜索问题或回答…" value={filter} onChange={event=>search(event.target.value)} />}
      <Dropdown label="问答历史" icon="i-clock" variant="ghost" value={thread} disabled={loading || !!pending}
      placeholder={loading ? '正在载入…' : searching ? `匹配 ${threads.length} 个问答` : '新问答'} searchable={!searching && threads.length>6} choose={id => {
        if (id==='more') void fetchThreads(filter,threads.at(-1)?.cursor);
        else if (id!==thread) void restore(id);
      }} items={[...threads.map(item => ({value:item.id,label:item.title})),...(moreThreads?[{value:'more',label:'加载更多问答'}]:[])]} /></div>
    <div className="kb-answers">
      {!turns.length && !pending && <p>可以询问资料内容、整理成新文档，或选中一篇文档后让 AI 修改。保存前会请你确认。</p>}
      {history.render(index => index < olderIds.length ? page(index,renderTurn) : renderTurn(turns[index-olderIds.length]), <>
      {pending && <article>
        <UserQuestion question={pending.question} scope={pending.scope} />
        <div className="kb-reply">
          <div className="work-activity">
            <div role="status"><span className="work-star" aria-hidden="true">✳</span>{stage} · <RunElapsed since={pending.since} /></div>
            {!!activity.length && <div className="work-log" aria-label="知识库操作记录">
              {activity.map((entry,index) => <div key={index} title={entry}>{entry}</div>)}
            </div>}
          </div>
          {partial && <Markdown text={partial} passive />}
        </div>
      </article>}
      {error && <div role="alert">{error}</div>}
      </>)}
    </div>
    {history.paused && <button className="kb-latest" onClick={resume}>回到最新回复 ↓</button>}
    <div className="kb-question">
      <Dropdown label="引用范围" icon="i-book" disabled={loading || !!pending} value={scopeKey(scope)} title={scope.path ?? '整个知识库'} choose={key=>choose(scopes.get(key)!)}
        items={Array.from(scopes,([value,item])=>({value,label:scopeName(item),detail:item.kind==='file'?item.path:undefined}))} />
      {missing && <small role="alert">引用资料已移动或不存在，请重新选择范围。</small>}
      {unavailable && <small role="alert">原模型已不可用，请选择其他模型。</small>}
      <textarea aria-label="知识库提问" placeholder="提问、新建或修改文档…" disabled={loading || !!pending} value={question} onChange={event => type(event.target.value)} onKeyDown={event => {
        if (event.key === 'Enter' && !event.nativeEvent.isComposing && !event.shiftKey) {event.preventDefault(); void ask();}
      }} />
      <small>独立问答 · 所选资料发送至智能体模型，不进入最近会话</small>
      {dirty && <small>请先保存当前编辑</small>}
      <footer><Dropdown label="知识库模型" variant="ghost" icon="i-cpu" disabled={!!pending || loading} searchable={routes.length>5}
        value={model ? routeKey(model) : ''} caption={model?.model ?? '自动路由'} choose={value => selectModel(routes.find(item => routeKey(item)===value))}
        items={[{value:'',label:'自动路由'},...routes.map(item => ({value:routeKey(item),label:item.model,detail:item.provider}))]} />
        {pending ? <button className="btn" onClick={() => {request.current?.abort(); type(pending.question);}}>停止</button> : <button className="btn primary" disabled={disabled || !question.trim()} onClick={()=>ask()}>发送</button>}</footer>
    </div>
  </aside>;
}
