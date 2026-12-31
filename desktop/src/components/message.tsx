import { memo, useContext, useEffect, useState } from 'react';
import { API } from '../lib/api';
import { activeReceipt, runLabel } from '../lib/web-run-state';
import { Icon } from './icons';
import { ArtifactLinks, Markdown, plainText } from './markdown';
import { IconButton, useCopy } from './CopyButton';
import { ActionMenu } from './page-actions';
import { ContextTarget } from './context-menu';
import { copyText } from '../lib/clipboard';
import { MessageComposer } from './composer';
import { store, useApp } from '../lib/store';
import { isTauri } from '../lib/tauri';
import { workRow } from '../lib/work-log';
import { colors, memberHint, teamConfig, teamMentions } from '../lib/team';
import { saveToLibrary } from '../lib/knowledge';
import { KnowledgeDraftCard } from './knowledge-draft';
import { KnowledgeSources } from './knowledge-sources';
import { WorkSources } from './work-card';
import { collectArtifacts } from '../lib/artifacts';
import type { ChatMessage, ToolCall } from '../lib/types';
import { ConversationTurn } from './work-activity';
import { ApprovalCard } from './approval-card';
import { CodingTeamActivity, TeamActivity } from './team-activity';
import { Delivery, TeamDelivery } from './delivery';
import { ReviewFiles } from '../features/project/review/Review';
import { ProjectPlugin, PluginProposal } from '../plugins/project-card';

function WebReplyStatus({msg}:{msg:ChatMessage}) {
  const {activeId,agentId} = useApp();
  const [status,setStatus] = useState('checking');
  useEffect(() => {
    const request = new AbortController();
    const {signal} = request;
    let timer:number | undefined;
    let tracked:string | undefined;
    async function check() {
      try {
        const {runs} = await API.webRuns(agentId,signal);
        if (signal.aborted) return;
        const receipt = runs.find(item => item.chat === activeId && (!tracked || item.id === tracked));
        if (!activeReceipt(receipt?.status)) {
          if (tracked || receipt?.status === 'completed') await store.refreshWebReply(msg,signal);
          if (!signal.aborted) setStatus(receipt?.status ?? 'unknown');
          return;
        }
        tracked = receipt!.id;
        setStatus(receipt!.status);
      } catch {
        if (signal.aborted) return;
        setStatus('offline');
      }
      timer = window.setTimeout(check,3000);
    }
    void check();
    return () => { request.abort(); window.clearTimeout(timer); };
  },[activeId,agentId,msg]);
  const checking = status === 'checking' || status === 'offline' || activeReceipt(status);
  return <div className="stopped" role="status">
    {status === 'checking' ? '正在同步任务状态' : status === 'offline' ? '暂时无法确认任务状态，正在重试' : runLabel(status)}
    {!checking && msg.stopped && <button className="btn" onClick={() => store.resume()}>继续</button>}
  </div>;
}

function MentionText({msg}: {msg: ChatMessage}) {
  const {config} = useApp();
  const hits = teamMentions(msg.text, teamConfig(config).members);
  const parts = [];
  let position = 0;
  for (const {from,to,role} of hits) {
    if (msg.teamIds && !msg.teamIds.includes(role.id)) continue;
    parts.push(msg.text.slice(position,from), <span key={from} className="team-chip" title={memberHint(role)} style={{color:colors[role.color]}}>
      <Icon name={role.icon} />{msg.text.slice(from,to)}</span>);
    position = to;
  }
  return <>{parts}{msg.text.slice(position)}</>;
}

function Recover({ messageId, tools }: { messageId: string; tools: ToolCall[] }) {
  const failed = tools.find((t) => t.status === 'fail');
  if (!failed) return (
    <button className="btn" onClick={() => store.retryMessage(messageId)}>重新发送这条指令</button>
  );
  return (
    <div className="recover">
      <button className="btn primary" onClick={() => store.retryMessage(messageId)}>
        重新发送整轮指令
      </button>
      <button
        className="btn"
        onClick={() => {
          store.setView('files');
          void store.openDir('logs');
        }}
      >
        查看日志
      </button>
      <button className="btn ghost" onClick={() => store.dismissToolFailure(messageId, failed.id)}>
        忽略这次失败
      </button>
      <span className="hint">
        已完成的操作可能重复执行，请先核对结果。
      </span>
    </div>
  );
}

function exportReply(message: ChatMessage) {
  const link = document.createElement('a');
  link.href = URL.createObjectURL(new Blob([message.text], { type: 'text/markdown;charset=utf-8' }));
  link.download = `BlockCell-${message.id.replace(/[^\w-]/g, '').slice(-24)}.md`;
  link.click();
  window.setTimeout(() => URL.revokeObjectURL(link.href), 1000);
}

function ReplyOptions({ msg, copy }: { msg: ChatMessage; copy: (text: string) => void }) {
  const hasRun = !!msg.traceId || !!msg.tools?.length || !!msg.approval || !!msg.plan?.length;
  return <>
    <button role="menuitem" onClick={() => copy(plainText(msg.text))}>复制为纯文本</button>
    <button role="menuitem" onClick={() => copy(msg.text)}>复制 Markdown</button>
    <button role="menuitem" onClick={() => exportReply(msg)}>导出 Markdown 文件</button>
    <button role="menuitem" onClick={() => saveToLibrary({agent:store.getSnapshot().agentId, name:'对话摘录.md', text:msg.text})}>保存到知识库</button>
    {hasRun && <button role="menuitem" onClick={() => {
      store.output.runTarget = msg.id; store.setInspTab('run');
    }}>查看本轮运行详情</button>}
  </>;
}

function MessageActions({ msg, latest }: { msg: ChatMessage; latest?: boolean }) {
  const composer = useContext(MessageComposer);
  const { copy, copied } = useCopy();
  if (!msg.text.trim() || msg.streaming || (msg.approval && !msg.approval.resolution)) return null;
  const user = msg.role === 'user';
  return <div className="message-actions" data-latest={latest} role="group" aria-label={user ? '提问操作' : '回复操作'}>
    <IconButton icon="i-copy" label="复制消息" copied={copied} onClick={() => void copy(msg.text)} />
    {user && composer && <IconButton icon="i-edit" label="编辑并重新发送" onClick={() => composer.current?.append(msg.text)} />}
    {!user && composer && <IconButton icon="i-quote" label="引用回复" onClick={() => composer.current?.quote(msg.text)} />}
    {!user && latest && composer && !store.historyOnly && !msg.failed && !msg.stopped && !msg.incomplete && <IconButton icon="i-play" label="继续执行" onClick={() => store.continueReply(msg.id)} />}
    {!user && composer && !msg.failed && !msg.stopped && !msg.incomplete && <IconButton icon="i-refresh" label="重新生成" onClick={() => void store.regenerate(msg)} />}
    {!user && <ActionMenu label="更多消息操作">
      <ReplyOptions msg={msg} copy={copy} />
    </ActionMenu>}
    <span className="copy-status" role="status">{copied ? '已复制' : ''}</span>
  </div>;
}

export const MessageRow = memo(function MessageRow({ msg, compact, latest, projectRoot }: { msg: ChatMessage; compact?: boolean; latest?: boolean; projectRoot?: string }) {
  const composer = useContext(MessageComposer);
  if (msg.role === 'user') {
    return (
      <div className="msg user" data-question={msg.id}>
        <div className="msg-body">
          <ContextTarget label="提问操作" items={[
            ['复制消息', () => void copyText(msg.text, '消息')],
            !!composer && ['编辑并重新发送', () => composer.current?.append(msg.text)],
          ]}><p>{msg.text.includes('@') ? <MentionText msg={msg} /> : msg.text}</p></ContextTarget>
          {msg.refs?.filter(ref => ref.kind === 'knowledge').map(ref => <span className="ctx-chip" key={ref.id}><Icon name="i-book" />{ref.name}</span>)}
          {msg.refs?.filter(ref => ref.kind === 'file' && ref.path).map(ref => (
            <button className="ctx-chip" key={ref.id} title={ref.path} onClick={() => store.previewAttachment(ref.path!)}><Icon name="i-clip" /><span>{ref.name}</span></button>
          ))}
        </div>
        <MessageActions msg={msg} />
      </div>
    );
  }

  const files = collectArtifacts([msg], projectRoot).filter(file => !file.draft);
  const changed = msg.tools?.some(tool => tool.changes?.length);
  const root = projectRoot && (msg.projectTurn === projectRoot || files.some(file => file.project)) ? projectRoot : undefined;
  const linkedHistory = !msg.projectTurn && msg.historySessionId && projectRoot && store.historyProjectRoot(msg.historySessionId) === projectRoot;
  const waiting = msg.approval && !msg.approval.resolution;
  const delegated = msg.tools?.some(tool => tool.taskId);
  const mcpCalls = !msg.streaming ? msg.tools?.filter(tool => tool.name.includes('__')) : undefined;
  if (!msg.phases?.length && !mcpCalls?.length && !msg.reviewTurn && !msg.text.trim() && !msg.streaming && !msg.failed && !msg.stopped && !msg.incomplete && !waiting && !files.length && !delegated && !changed && !msg.knowledgeDrafts?.length) return null;
  const active = msg.tools?.find(tool => tool.status === 'run');
  const webReply = latest && msg.incomplete && store.getSnapshot().sessions.some(session => session.id === store.getSnapshot().activeId && session.serverId);
  const working = msg.streaming && !waiting;
  const typing = working && !!msg.text.trim() && !active && !msg.activities?.length && !msg.drafts?.length;
  return (
    <div className={`msg ai${typing ? ' streaming-text' : ''}`}>
      <div className="av">
        <Icon name="i-cell" />
      </div>
      <div className="msg-body">
        <div className="msg-head">
          <span className="who">BlockCell</span>
          {!msg.streaming && !webReply && msg.meta && <span className={msg.meta === '已完成' ? 'meta local-timing' : 'meta'}>{msg.meta}</span>}
          {msg.finishedAt && msg.startedAt && msg.finishedAt >= msg.startedAt && <span className="meta local-timing">耗时 {Math.max(1,Math.round((msg.finishedAt-msg.startedAt)/1000))} 秒</span>}
          <span className="time">{msg.time}</span>
        </div>

        <div className="turn-activity">
          {msg.coding_team && <CodingTeamActivity team={msg.coding_team} />}
          {delegated && <TeamActivity tools={msg.tools!} />}
          <ConversationTurn msg={msg} />
        </div>
        {msg.text.trim() ? <ArtifactLinks.Provider value={files}>
          <WorkSources.Provider value={msg.knowledgeSources}>
            <Markdown text={msg.text} messageId={msg.id} projectRoot={linkedHistory ? projectRoot : root} foldCode={!msg.streaming} compact={compact}
              replyMenu={!msg.streaming && !waiting && <>
                <button role="menuitem" onClick={() => void copyText(msg.text, '回复')}>复制全文</button>
                {composer && <button role="menuitem" onClick={() => composer.current?.quote(msg.text)}>引用回复</button>}
                <ReplyOptions msg={msg} copy={text => void copyText(text, '回复')} />
              </>}
              cards={msg.failed || msg.stopped || msg.incomplete || msg.projectTurn ? undefined : msg.streaming ? 'streaming' : projectRoot ? 'history' : 'ready'} />
          </WorkSources.Provider>
        </ArtifactLinks.Provider> : null}
        {msg.knowledgeDrafts?.map(draft => <KnowledgeDraftCard key={draft.path} draft={draft} />)}
        {!!mcpCalls?.length && <details className="mcp-activity" open={mcpCalls.some(tool => ['fail','rejected'].includes(tool.status))}>
          <summary>MCP 调用 · {mcpCalls.length} 次</summary>
          {mcpCalls.map(tool => <div key={tool.id}>{tool.name.replace('__', ' · ')} · {tool.status === 'ok' ? '完成' : workRow(tool).detail} {tool.duration}
            {isTauri() && ['fail','rejected'].includes(tool.status) && <button onClick={() => store.openMcp(tool.name.split('__')[0])}>检查连接与授权 →</button>}
          </div>)}
        </details>}
        {!!msg.knowledgeSources?.length && <KnowledgeSources key={msg.id} sources={msg.knowledgeSources} streaming={msg.streaming}
          open={source => { store.setFilter('knowledge', JSON.stringify(source)); store.setView('knowledge'); }} />}
        {msg.approval && (waiting || msg.streaming) && <ApprovalCard key={msg.approval.requestId} approval={msg.approval} />}
        {!msg.streaming && !waiting && !msg.failed && !msg.stopped && !msg.incomplete && (!msg.projectTurn || root) &&
          (delegated ? <TeamDelivery msg={msg} files={files} root={root ?? (!msg.projectTurn ? projectRoot : undefined)} /> :
            (files.length > 0 || changed) && <Delivery msg={msg} files={files} root={root} />)}

        {/* 有待处理的授权时先让人决策，恢复动作等拒绝后再出现 */}
        {msg.failed && !(msg.approval && !msg.approval.resolution) && (
          <>
            {msg.failureReason && <div className="turn-error" role="status">回复未完成：{msg.failureReason}</div>}
            <Recover messageId={msg.id} tools={msg.tools ?? []} />
          </>
        )}

        {webReply ? <WebReplyStatus msg={msg}/> : (msg.stopped || msg.incomplete) && (
          <div className="stopped">
            <Icon name="i-stop" />
            {msg.incomplete ? '此轮回复未完成' : '已停止生成'}
            {msg.stopped && <button className="btn" onClick={() => store.resume()}>
              继续
            </button>}
          </div>
        )}
        {!msg.streaming && msg.reviewTurn && root && store.output.project && <ReviewFiles project={store.output.project} turn={msg.reviewTurn} />}
        {latest && projectRoot && !waiting && <ProjectPlugin message={msg} />}
        {latest && !projectRoot && !msg.streaming && !waiting && !msg.failed && !msg.stopped && !msg.incomplete && <PluginProposal message={msg} />}
        <MessageActions msg={msg} latest={latest} />
      </div>
    </div>
  );
});
