import { useEffect, useState } from 'react';
import { isTauri } from '../lib/tauri';
import { checkHistory, decodeRange, decodePage, expandReply, indexedHistory, taskBelongsTo } from '../lib/history';
import { API } from '../lib/api';
import { useMenuFocus } from '../components/focus';
import { Icon } from '../components/icons';
import { folderLabel, workspaceFile } from '../lib/native-files';
import { store, useApp } from '../lib/store';
import type { ChatMessage, SessionSummary } from '../lib/types';

/** 会话导出成 Markdown：只写用户能看懂的部分，工具入参与结果不搬 */
function toMarkdown(messages: ChatMessage[]): string {
  const lines: string[] = [];
  for (const msg of messages) {
    const who = msg.role === 'user' ? '我' : msg.role === 'assistant' ? '助手' : msg.role;
    lines.push(`## ${who}${msg.time ? ` · ${msg.time}` : ''}`, '');
    if (msg.text) lines.push(msg.text, '');
    if (msg.tools?.length) {
      lines.push(`_调用工具：${msg.tools.map((t) => t.name).join('、')}_`, '');
    }
    if (msg.artifact) lines.push(`_产出：${msg.artifact.name}（${msg.artifact.meta}）_`, '');
  }
  return lines.join('\n')+'\n';
}

async function* markdownChunks(session:SessionSummary | undefined,messages:ChatMessage[]) {
  yield `# ${session?.title ?? '会话'}\n\n> 导出时间：${new Date().toLocaleString()}\n\n`;
  const marker = messages[0]?.history?.count ? messages[0] : undefined;
  const count = marker?.history?.count ?? 0;
  let offset = 0;
  for (let start=0; marker && start<count; start+=30) {
    if (!session?.serverId) throw new Error('会话不存在');
    const end = Math.min(start+30,count);
    const page = await API.session(session.serverId,session.agent,{limit:end-start,before:end,generation:marker.history?.generation});
    if (page.offset !== offset) throw new Error('会话历史已变化');
    offset += page.messages.length;
    yield toMarkdown(decodeRange(session,page,marker,start,end).flat());
  }
  const stubs=marker ? [] : messages.filter(row=>row.history && row.role==='user');
  let generation:string|undefined;
  for (let start=0; start<stubs.length; start+=30) {
    if (!session?.serverId) throw new Error('会话不存在');
    const batch=stubs.slice(start,start+30);
    const page=await API.session(session.serverId,session.agent,{limit:batch.length,before:start+batch.length,generation});
    generation ??= page.generation;
    const boundary=stubs[start+batch.length]?.history?.offset ?? stubs[0].history!.boundary;
    if (page.generation!==generation || page.offset===undefined || page.offset+page.messages.length!==boundary) throw new Error('会话历史已变化');
    yield toMarkdown(decodePage(session,page,batch).flat());
  }
  const recent=messages.filter(row=>!row.history);
  for (let index=0;index<recent.length;index+=30) {
    yield toMarkdown(await Promise.all(recent.slice(index,index+30).map(expandReply)));
  }
}

async function exportHistory(name:string, chunks:AsyncIterable<string>) {
  if (!isTauri() || !navigator.platform.includes('Mac')) {
    const parts: BlobPart[] = [];
    for await (const chunk of chunks) parts.push(new Blob([chunk]));
    download(name,new Blob(parts,{type:'text/markdown;charset=utf-8'}));
    return true;
  }
  const { invoke } = await import('@tauri-apps/api/core');
  const ticket = await invoke<string|null>('history_export',{operation:'begin',name});
  if (!ticket) return false;
  try {
    for await (const chunk of chunks) {
      for (let start=0; start<chunk.length;) {
        let end = Math.min(start+256*1024,chunk.length);
        const last = chunk.charCodeAt(end-1);
        if (end < chunk.length && last >= 0xd800 && last <= 0xdbff) end--;
        await invoke('history_export',{operation:'write',ticket,text:chunk.slice(start,end)});
        start = end;
      }
    }
    await invoke('history_export',{operation:'commit',ticket});
    return true;
  } catch (error) {
    await invoke('history_export',{operation:'abort',ticket}).catch(()=>{});
    throw error;
  }
}

function download(name: string, file: Blob): void {
  const url = URL.createObjectURL(file);
  const a = document.createElement('a');
  a.href = url;
  a.download = name;
  document.body.appendChild(a);
  a.click();
  a.remove();
  window.setTimeout(() => URL.revokeObjectURL(url), 4000);
}

export function useSessionExport() {
  const [exporting, setExporting] = useState(false);
  async function exportSession(session: SessionSummary) {
    if (exporting) return;
    const raw = session.title.replace(/[/\\:*?"<>|]/g, '-');
    const name = `${raw.replace(/[。．.、\s]+$/, '') || '会话'}.md`;
    try {
      setExporting(true);
      let messages = store.getSnapshot().messages[session.id];
      if (!messages?.length && session.serverId) {
        const detail = await API.session(session.serverId, session.agent, {limit:30});
        checkHistory(detail, session);
        messages = indexedHistory(session.id, detail);
      }
      if (!messages?.length || messages[0].preview) return store.toast('暂无可完整导出的会话内容');
      if (await exportHistory(name, markdownChunks(session, messages))) store.toast('已导出会话');
    } catch { store.toast('无法导出完整会话，请重试'); }
    finally { setExporting(false); }
  }
  return { exporting, exportSession };
}

export function ChatActions() {
  const app = useApp();
  const session = app.sessions.find(item => item.id === app.activeId);
  const [menu, setMenu] = useState(false);
  const { exporting, exportSession } = useSessionExport();
  const menuRef = useMenuFocus(menu, () => setMenu(false));

  const messages = app.messages[app.activeId] ?? [];
  const active = session ? app.tasks.filter(task => task.agentType && !task.terminal && taskBelongsTo(task, session)).length : 0;
  const delegated = messages.at(-1)?.tools?.some(tool => tool.name === 'agent');
  const tracking = active > 0 || (session?.state === 'run' && (delegated || app.inspTab === 'run' && app.inspector));
  useEffect(() => {
    if (!app.live || !session) return;
    const refresh = () => { if (!store.getSnapshot().loads.tasks.loading) store.refresh('tasks'); };
    if (tracking || delegated || (app.inspector && app.inspTab === 'run')) refresh();
    if (!tracking) return;
    const timer = window.setInterval(refresh, 2000);
    return () => window.clearInterval(timer);
  }, [app.live, session?.id, app.agentId, tracking, delegated, app.inspector, app.inspTab]);
  const emptyThread = app.activeId === 'new' || messages.length === 0;
  let lastReply: ChatMessage | undefined;
  if (menu) {
    for (let index = messages.length - 1; index >= 0; index--) {
      if (messages[index].role === 'assistant' && messages[index].text) {
        lastReply = messages[index];
        break;
      }
    }
  }

  return <>
    {!!active && !app.inspector && <button className="team-running" onClick={() => store.setInspTab('run')} title="查看协作任务">协作中 · {active}</button>}
    {store.output.project ? <button className="icon-btn" title="在当前项目中新建会话 ⌘N" aria-label="新建会话" onClick={() => store.newSession()}>
      <Icon name="i-plus" />
    </button> : <button className="icon-btn" title={folderLabel} aria-label={folderLabel} onClick={() => void workspaceFile(app.agentId, '.', 'open_directory')}>
      <Icon name="i-folder" />
    </button>}
    <button
      className={`icon-btn${app.inspector ? ' on' : ''}`}
      title="切换右侧面板 ⌘I" aria-label="切换右侧面板"
      aria-expanded={app.inspector}
      onClick={() => store.toggleInspector()}
    >
      <Icon name="i-sidebar" />
      {app.approvals > 0 && <span className="badge">{app.approvals}</span>}
    </button>
    <div style={{ position: 'relative' }}>
      <button
        className={`icon-btn${menu ? ' on' : ''}`}
        title="更多"
        aria-label="会话操作"
        aria-haspopup="menu"
        aria-expanded={menu}
        onClick={(e) => {
          e.stopPropagation();
          e.currentTarget.focus();
          setMenu((v) => !v);
        }}
      >
        <Icon name="i-more" />
      </button>
      {menu && (
        <div className="ctx-menu pane-menu" role="menu" aria-label="会话操作" tabIndex={-1} ref={menuRef} onClick={(e) => e.stopPropagation()}>
          {store.output.project && <button role="menuitem" onClick={() => { setMenu(false); void workspaceFile(app.agentId, '.', 'open_directory'); }}>
            <Icon name="i-folder" />打开默认工作区
          </button>}
          <button
            role="menuitem"
            disabled={!session || emptyThread || exporting || !!messages[0]?.preview}
            onClick={() => {
              setMenu(false);
              if (session) void exportSession(session);
            }}
          >
            <Icon name="i-doc" /> {exporting ? '正在导出…' : '导出为 Markdown'}
          </button>
          <button
            role="menuitem"
            disabled={!lastReply}
            onClick={() => {
              setMenu(false);
              void navigator.clipboard
                .writeText(lastReply?.text ?? '')
                .then(() => store.toast('已复制最后一条回复'))
                .catch(() => store.toast('复制失败：系统不允许写剪贴板'));
            }}
          >
            <Icon name="i-clip" /> 复制最后一条回复
          </button>
          <button
            role="menuitem"
            disabled={emptyThread}
            className="danger"
            onClick={() => {
              setMenu(false);
              void store.deleteSession(app.activeId);
            }}
          >
            <Icon name="i-x" /> 删除这个会话
          </button>
        </div>
      )}
    </div>
  </>;
}
