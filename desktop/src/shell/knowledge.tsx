import { useEffect, useMemo, useRef, useState, type DragEvent } from 'react';
import { Icon } from '../components/icons';
import { ActionMenu, RefreshAction } from '../components/page-actions';
import { ContextTarget } from '../components/context-menu';
import { copyText } from '../lib/clipboard';
import { Questions } from './knowledge-questions';
import { store, useApp } from '../lib/store';
import { library, type Entry } from '../lib/knowledge';
import type { KnowledgeSource } from '../lib/types';
import { LibraryDialog, join, leaf, parent, type Operation } from './knowledge-dialog';
import { LibraryEditor } from './knowledge-editor';
import { KnowledgeBin, type Removed } from './knowledge-bin';

type Hit = KnowledgeSource & {text: string};

export default function Knowledge() {
  const app = useApp();
  const agent = app.agentId;
  const [entries, list] = useState<Entry[]>([]);
  const [query, search] = useState('');
  const [hits, results] = useState<Hit[]>();
  const [bin, recycle] = useState(false);
  const [removed, trash] = useState<Removed[]>([]);
  const [binError, setBinError] = useState('');
  const [binLoading, loadBin] = useState(true);
  const [expanded, expand] = useState(new Set<string>());
  const [selected, select] = useState('');
  const [location, locate] = useState({line:0,jump:0});
  const [mode, setMode] = useState<'编辑' | '分屏' | '预览'>('预览');
  const [dirty, setDirty] = useState(false);
  const [questions, show] = useState<boolean>();
  const [operation, dialog] = useState<Operation>();
  const [version, reload] = useState(0);
  const [error, fail] = useState('');
  const [loading, load] = useState(true);
  const [progress, importing] = useState('');
  const files = useRef<HTMLInputElement>(null);
  const directory = useRef<HTMLInputElement>(null);
  const current = entries.find(entry => entry.path === selected);
  const path = dirty || (current && !current.folder) ? selected : '';
  const folder = path ? parent(path) : selected;
  const refresh = () => reload(value => value + 1);
  useEffect(() => {
    window.addEventListener('focus', refresh);
    return () => window.removeEventListener('focus', refresh);
  }, []);
  useEffect(() => {
    const request = new AbortController();
    fail(''); load(true);
    let timer:number;
    async function sync() {
      try {
        if (document.hidden && timer) return;
        const result = await library<{entries:Entry[]}>(agent,'list',{},request.signal);
        if (request.signal.aborted) return;
        const next = result.entries.sort((left,right) => Number(right.folder) - Number(left.folder) || left.path.localeCompare(right.path, 'zh'));
        list(previous => previous.length === next.length && previous.every((item,index) => item.path === next[index].path && item.stamp === next[index].stamp && item.folder === next[index].folder) ? previous : next);
      } catch (reason) {if (!request.signal.aborted && !timer) fail(String(reason));}
      finally {
        if (!request.signal.aborted) {load(false); timer = window.setTimeout(sync,20000);}
      }
    }
    void sync();
    return () => {clearTimeout(timer); request.abort();};
  }, [agent, version]);
  useEffect(() => {
    const request = new AbortController();
    loadBin(true); setBinError('');
    library<{entries:Removed[]}>(agent,'recycle',{},request.signal).then(result => {
      if (!request.signal.aborted) trash(result.entries);
    }).catch(reason => {if (!request.signal.aborted) setBinError(String(reason));}).finally(() => {if (!request.signal.aborted) loadBin(false);});
    return () => request.abort();
  }, [agent, version]);
  useEffect(() => {
    results(undefined);
    if (!query.trim()) return;
    const request = new AbortController();
    const timer = setTimeout(() => library<Hit[]>(agent, 'search', {query}, request.signal).then(rows => {
      if (!request.signal.aborted) results(rows);
    }).catch(reason => {if (!request.signal.aborted) fail(String(reason));}), 250);
    return () => {clearTimeout(timer); request.abort();};
  }, [agent, query, version]);
  const tree = useMemo(() => {
    const children = new Map<string, Entry[]>();
    const counts = new Map<string, number>();
    for (const entry of entries) {
      let dir = parent(entry.path);
      if (!children.has(dir)) children.set(dir, []);
      children.get(dir)!.push(entry);
      if (entry.folder) continue;
      for (;;) {
        counts.set(dir, (counts.get(dir) ?? 0) + 1);
        if (!dir) break;
        dir = parent(dir);
      }
    }
    return {children, counts};
  }, [entries]);
  function open(target:string, editMode = false, first = 0) {
    if (dirty && target !== selected) return store.toast('请先保存当前文档');
    select(target); setMode(editMode ? '编辑' : '预览'); locate(previous => ({line:first,jump:previous.jump+1})); recycle(false);
    expand(previous => {
      const next = new Set(previous);
      for (let dir = parent(target); dir; dir = parent(dir)) next.add(dir);
      return next;
    });
  }
  useEffect(() => {
    if (!app.filters.knowledge) return;
    const source: KnowledgeSource = JSON.parse(app.filters.knowledge);
    search(''); open(source.path, false, source.line);
    store.setFilter('knowledge', '');
  }, [app.filters.knowledge, app.filterSeq]);
  function done(to:string) {
    if (!operation) return;
    const {action} = operation;
    dialog(undefined); search(''); refresh();
    open(to, action === 'save');
  }
  async function remove(target:string) {
    if (dirty) return;
    try {
      const {id} = await library<{id:string}>(agent,'trash',{path:target});
      if (store.getSnapshot().agentId !== agent) return;
      if (selected === target || selected.startsWith(`${target}/`)) open('');
      refresh();
      store.toast(`已将「${leaf(target)}」移入回收站`, {label:'撤销',run:async () => {
        if (store.getSnapshot().agentId !== agent) return;
        try {
          await library(agent,'restore',{id});
          refresh(); store.toast('已恢复到原位置');
        } catch (reason) { store.toast(`恢复失败：${String(reason)}`); }
      }});
    } catch (reason) { store.toast(String(reason)); }
  }
  function create(folderOnly=false, directory=folder) {
    dialog({action:folderOnly ? 'mkdir' : 'save', path:join(directory,''), folder:folderOnly});
  }
  async function importFiles(input: HTMLInputElement) {
    const batch = Array.from(input.files ?? []);
    input.value = '';
    const docs = batch.filter(file => /\.md$/i.test(file.name));
    let success = 0;
    let firstError = '';
    for (const [index, file] of docs.entries()) {
      if (store.getSnapshot().agentId !== agent) return;
      importing(`导入 ${index+1} / ${docs.length}`);
      try {
        if (file.size > 1048576) throw new Error('超过 1 MiB');
        const text = new TextDecoder('utf-8', {fatal:true}).decode(await file.arrayBuffer());
        await library(agent, 'save', {path:join(folder, file.webkitRelativePath || file.name), text}); success++;
      } catch (reason) { firstError ||= `${file.name}：${reason}`; }
    }
    importing(''); refresh(); store.toast(`已导入 ${success} 篇，跳过 ${batch.length-success} 项${firstError ? ` · ${firstError}` : ''}`);
  }
  function drop(event:DragEvent, dir:string) {
    event.preventDefault(); event.stopPropagation();
    const from = entries.find(item => item.path === event.dataTransfer.getData('application/x-knowledge'));
    if (!from || dirty || parent(from.path) === dir) return;
    const to = join(dir, leaf(from.path));
    void library(agent,'move',{path:from.path,to}).then(() => {refresh(); open(to);}).catch(reason => store.toast(String(reason)));
  }
  function rows(dir:string, depth:number):React.ReactNode {
    return tree.children.get(dir)?.map(item => {
      const {path:target,folder:isFolder} = item;
      const visible = expanded.has(target);
      const visit = () => {
        if (isFolder) {const next = new Set(expanded); if (visible) next.delete(target); else next.add(target); expand(next);}
        open(target);
      };
      const actions = <>
        <button role="menuitem" disabled={dirty} onClick={visit}>{isFolder ? visible ? '收起' : '展开' : '打开文档'}</button>
        {isFolder && <>
          <button role="menuitem" disabled={dirty} onClick={() => create(false, target)}>新建文档</button>
          <button role="menuitem" disabled={dirty} onClick={() => create(true, target)}>新建文件夹</button>
        </>}
        <button role="menuitem" onClick={() => void copyText(target, '知识库路径')}>复制路径</button>
        <button role="menuitem" disabled={dirty} onClick={() => dialog({action:'move',path:target,folder:isFolder})}>重命名或移动</button>
        <button role="menuitem" disabled={dirty} className="danger" onClick={() => remove(target)}>移入回收站</button>
      </>;
      return <div key={target}><ContextTarget label={`${target} 操作`} menu={actions}><div className={`kb-item${target === selected ? ' active' : ''}`} style={{paddingLeft:Math.min(depth,6)*13}}
        draggable={!dirty} onDragStart={event => event.dataTransfer.setData('application/x-knowledge',target)}
        onDragOver={event => event.preventDefault()} onDrop={event => drop(event,isFolder ? target : dir)}>
        <button title={target} data-context-target aria-expanded={isFolder ? visible : undefined} aria-current={target === selected ? 'true' : undefined} onClick={visit}>
          <span className="kb-caret">{isFolder && <Icon name={visible ? 'i-chev-d' : 'i-chev-r'} />}</span>
          <Icon name={isFolder ? 'i-folder' : 'i-doc'} />
          <span className="kb-name">{leaf(target)}</span>
          {isFolder && <small>{tree.counts.get(target) ?? 0}</small>}
        </button>
        {!dirty && <ActionMenu label={`${target} 操作`}>{actions}</ActionMenu>}
      </div></ContextTarget>{isFolder && visible && rows(target,depth+1)}</div>;
    });
  }
  return <main className="kb" aria-label="知识库">
    <aside className="kb-tree"><header><strong>知识库</strong>
      <button className="icon-btn" disabled={dirty} aria-label="新建文件夹" data-tip="新建文件夹" onClick={() => create(true)}><Icon name="i-folder-plus" /></button>
      <button className="icon-btn" disabled={dirty} aria-label="新建文档" data-tip="新建文档" onClick={() => create()}><Icon name="i-plus" /></button>
    </header>
      <input hidden ref={files} type="file" multiple accept=".md" onChange={event => void importFiles(event.target)} />
      <input hidden ref={node => {directory.current = node; node?.setAttribute('webkitdirectory','');}} type="file" multiple onChange={event => void importFiles(event.target)} />
      <label className="kb-search"><Icon name="i-search" />
        <input type="search" data-page-search value={query} aria-label="搜索知识库" placeholder="搜索标题或正文" onChange={event => search(event.target.value)} />
        {!query && <kbd>{/Mac/.test(navigator.platform) ? '⌘ F' : 'Ctrl F'}</kbd>}
      </label>
      <div className="kb-summary" onDrop={event => drop(event,'')} onDragOver={event => event.preventDefault()}>
        <span>{query.trim() ? '搜索结果' : `文档目录 · ${tree.counts.get('') ?? 0}`}</span>
        <RefreshAction loading={loading || binLoading} refresh={refresh} />
        <button title="打开根目录" onClick={() => {search(''); open('');}}>全部</button>
      </div>
      <div className="kb-scroll">
        {error && <p role="alert">{error}</p>}{progress && <p>{progress}</p>}
        {query.trim() ? <>
          {entries.filter(item => item.path.toLowerCase().includes(query.trim().toLowerCase())).map(item => <button className="kb-hit" key={item.path} onClick={() => {open(item.path); search('');}}>{item.path}</button>)}
          {hits?.map((hit,index) => <button className="kb-hit" key={index} onClick={() => open(hit.path,false,hit.line)}>{hit.path} · {hit.title || `第 ${hit.line} 行`}<small>{hit.text.slice(0,100)}</small></button>)}
          {!hits ? <p>检索中…</p> : !hits.length && !entries.some(item => item.path.toLowerCase().includes(query.trim().toLowerCase())) && <p>没有匹配的资料</p>}
        </> : rows('',0)}
      </div>
      <div className="kb-foot">
        <button disabled={!!progress} onClick={() => files.current?.click()}><Icon name="i-import" />导入 Markdown</button>
        <button disabled={!!progress} onClick={() => directory.current?.click()}><Icon name="i-folder-open" />导入文件夹</button>
        <button disabled={dirty} aria-label="回收站" aria-pressed={bin} onClick={() => {
          if (bin) return;
          open(''); search(''); if (questions) show(false); recycle(true); refresh();
        }}><Icon name="i-trash" />回收站{!!removed.length && <small>{removed.length}</small>}</button>
      </div>
    </aside>
    {bin ? <KnowledgeBin agent={agent} entries={removed} loading={binLoading} error={binError} refresh={refresh} /> :
    <section className="kb-document"><header><strong title={selected}>{selected || '全部文档'}</strong>
      {path && <div className="kb-modes" role="group" aria-label="文档视图">
        {(['编辑','分屏','预览'] as const).map(item => <button key={item} aria-pressed={mode === item} onClick={() => setMode(item)}>{item}</button>)}
      </div>}
      {!questions && <button className="btn primary kb-ask-open" onClick={() => show(true)}><Icon name="i-spark" />问知识库</button>}</header>
      {path ? <LibraryEditor key={path} agent={agent} path={path} {...location} mode={mode} startEditing={() => setMode('编辑')} setDirty={setDirty} stamp={current?.stamp} /> :
        selected && !current && !loading ? <p role="alert">资料已移动或不存在，请在左侧重新选择。</p> :
        <div className="kb-home"><Icon name="i-book" /><h2>{folder || '我的知识库'}</h2>
          <p>{tree.counts.get(folder) ?? 0} 篇 Markdown 文档 · 在会话中输入 @知识库 引用资料</p>
          <button className="btn primary" onClick={() => create()}>新建文档</button> <button className="btn" onClick={() => create(true)}>新建文件夹</button> <button className="btn" disabled={!!progress} onClick={() => files.current?.click()}>导入 Markdown</button>
          {tree.children.get(folder)?.map(item => <button key={item.path} className="kb-link" onClick={() => open(item.path)}><Icon name={item.folder ? 'i-folder' : 'i-doc'} />{leaf(item.path)}</button>)}
        </div>}
    </section>}
    {questions !== undefined && <Questions visible={questions} path={path} folder={folder} entries={entries} dirty={dirty} close={() => show(false)}
      saveAnswer={text => dialog({action:'save',path:join(folder,'问答摘要.md'),text})}
      open={(target, first) => {search(''); open(target, false, first);}}
      saved={target => {search(''); refresh(); open(target);}} />}
    {operation && <LibraryDialog agent={agent} operation={operation} close={() => dialog(undefined)} done={done} />}
  </main>;
}
