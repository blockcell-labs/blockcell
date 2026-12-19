import { useEffect, useState } from 'react';
import { createPortal } from 'react-dom';
import { Dropdown } from '../components/Dropdown';
import { useDialogFocus } from '../components/focus';
import { library, type Entry, type SaveRequest } from '../lib/knowledge';
import { store } from '../lib/store';
import '../styles/knowledge.css';

export const parent = (path: string) => path.slice(0, Math.max(0, path.lastIndexOf('/')));
export const join = (dir: string, name: string) => dir ? `${dir}/${name}` : name;
export const leaf = (path: string) => path.split('/').pop()!;

export type Operation = {action: 'mkdir' | 'save' | 'move'; path: string; folder?: boolean; text?: string};

export function LibraryDialog({agent, operation, close, done}: {
  agent: string; operation: Operation; close: () => void; done: (path: string) => void;
}) {
  const {action, path, folder, text} = operation;
  const [name, rename] = useState(leaf(path));
  const [dir, change] = useState(parent(path));
  const [folders, setFolders] = useState<string[]>();
  const [busy, setBusy] = useState(false);
  const [error, fail] = useState('');
  const modal = useDialogFocus(true, () => { if (!busy) close(); });
  const title = {mkdir:'新建文件夹', save:text === undefined ? '新建文档' : '保存到知识库', move:'重命名或移动'}[action];
  useEffect(() => {
    const request = new AbortController();
    fail('');
    library<{entries: Entry[]}>(agent, 'list', {}, request.signal).then(result => {
      if (request.signal.aborted) return;
      setFolders(['', ...result.entries
        .filter(item => item.folder && !(action === 'move' && (item.path === path || item.path.startsWith(`${path}/`))))
        .map(item => item.path).sort()]);
    }).catch(reason => { if (!request.signal.aborted) fail(reason instanceof Error ? reason.message : String(reason)); });
    return () => request.abort();
  }, [agent, path, action]);
  async function submit() {
    if (busy) return;
    if (!name.trim() || /[\\/]/.test(name)) return fail('请输入名称，所在目录请在下方选择');
    const to = join(dir, name.trim() + (folder || /\.md$/i.test(name.trim()) ? '' : '.md'));
    setBusy(true);
    try {
      await library(agent, action, action === 'move' ? {path, to} : {path:to, text:text ?? ''});
      if (store.getSnapshot().agentId === agent) done(to);
    } catch (reason) { fail(reason instanceof Error ? reason.message : String(reason)); setBusy(false); }
  }
  return createPortal(<div className="kb-overlay"><div role="dialog" aria-modal="true" aria-label={title} ref={modal}>
    <form onSubmit={event => {event.preventDefault(); void submit();}}>
      <strong>{title}</strong>
        <label>{folder ? '文件夹名' : '文档名'}<input data-initial-focus value={name} onChange={event => rename(event.target.value)} placeholder={folder ? '文件夹名称' : '未命名.md'} /></label>
        <Dropdown label="保存位置" searchable variant="standard" icon="i-folder" value={dir} choose={change}
          items={(folders ?? []).map(value => ({value, label:value || '知识库根目录'}))} />
      {error && <span role="alert">{error}</span>}
      <footer><button type="button" className="btn" disabled={busy} onClick={close}>取消</button>
        <button type="submit" className="btn primary" disabled={busy || !folders}>保存</button></footer>
    </form>
  </div></div>, document.body);
}

export function SaveHost() {
  const [request, set] = useState<SaveRequest>();
  useEffect(() => {
    const open = (event: Event) => set((event as CustomEvent<SaveRequest>).detail);
    window.addEventListener('knowledge-save', open);
    return () => window.removeEventListener('knowledge-save', open);
  }, []);
  return request && <LibraryDialog agent={request.agent} operation={{action:'save', path:request.name, text:request.text}}
    close={() => set(undefined)} done={path => {set(undefined); store.toast(`已保存到知识库 · ${path}`);}} />;
}
