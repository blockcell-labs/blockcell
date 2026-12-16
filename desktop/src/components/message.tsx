import { memo, useContext } from 'react';
import { Icon } from './icons';
import { ArtifactLinks, Markdown, plainText } from './markdown';
import { IconButton, useCopy } from './CopyButton';
import { ActionMenu } from './page-actions';
import { MessageComposer } from './composer';
import { store } from '../lib/store';
import { collectArtifacts } from '../lib/artifacts';
import type { ChatMessage, ToolCall } from '../lib/types';
import { WorkActivity } from './work-activity';
import { ApprovalCard } from './approval-card';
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

function MessageActions({ msg, latest }: { msg: ChatMessage; latest?: boolean }) {
  const composer = useContext(MessageComposer);
  const { copy, copied } = useCopy();
  if (!msg.text.trim() || msg.streaming || (msg.approval && !msg.approval.resolution)) return null;
  const user = msg.role === 'user';
  const hasRun = !!msg.tools?.length || !!msg.approval || !!msg.plan?.length;
  return <div className="message-actions" data-latest={latest} role="group" aria-label={user ? '提问操作' : '回复操作'}>
    <IconButton icon="i-copy" label="复制消息" copied={copied} onClick={() => void copy(msg.text)} />
    {user && composer && <IconButton icon="i-edit" label="编辑并重新发送" onClick={() => composer.current?.append(msg.text)} />}
    {!user && composer && <IconButton icon="i-quote" label="引用回复" onClick={() => composer.current?.quote(msg.text)} />}
    {!user && composer && !msg.failed && !msg.stopped && !msg.incomplete && <IconButton icon="i-refresh" label="重新生成" onClick={() => void store.regenerate(msg.id)} />}
    {!user && <ActionMenu label="更多消息操作">
      <button role="menuitem" onClick={() => void copy(plainText(msg.text))}>复制为纯文本</button>
      <button role="menuitem" onClick={() => void copy(msg.text)}>复制 Markdown</button>
      <button role="menuitem" onClick={() => exportReply(msg)}>导出 Markdown 文件</button>
      {hasRun && <button role="menuitem" onClick={() => {
        store.output.runTarget = msg.id; store.setInspTab('run');
      }}>查看本轮运行详情</button>}
    </ActionMenu>}
    <span className="copy-status" role="status">{copied ? '已复制' : ''}</span>
  </div>;
}

export const MessageRow = memo(function MessageRow({ msg, compact, latest, projectRoot }: { msg: ChatMessage; compact?: boolean; latest?: boolean; projectRoot?: string }) {
  if (msg.role === 'user') {
    return (
      <div className="msg user">
        <div className="msg-body">
          <p>{msg.text}</p>
          {msg.refs?.filter(ref => ref.kind === 'file' && ref.path).map(ref => (
            <button className="ctx-chip" key={ref.id} title={ref.path} onClick={() => store.previewAttachment(ref.path!)}><Icon name="i-clip" /><span>{ref.name}</span></button>
          ))}
        </div>
        <MessageActions msg={msg} />
      </div>
    );
  }

  const files = collectArtifacts([msg], projectRoot).filter(file => !file.draft);
  const shortcuts = files.filter(file => !msg.text.includes(`](${file.path})`) && !msg.text.includes(`](./${file.path})`));
  const waiting = msg.approval && !msg.approval.resolution;
  if (!msg.text.trim() && !msg.streaming && !msg.failed && !msg.stopped && !msg.incomplete && !waiting && !files.length) return null;
  const active = msg.tools?.find(tool => tool.status === 'run');
  return (
    <div className="msg ai">
      <div className="av">
        <Icon name="i-cell" />
      </div>
      <div className="msg-body">
        <div className="msg-head">
          <span className="who">BlockCell</span>
          {!msg.streaming && msg.meta && <span className="meta">{msg.meta}</span>}
          <span className="time">{msg.time}</span>
        </div>

        {msg.text.trim() ? <ArtifactLinks.Provider value={files.map(file => file.path)}>
          <Markdown text={msg.text} foldCode={compact && !msg.streaming} />
        </ArtifactLinks.Provider> : null}
        {msg.streaming && (!msg.text.trim() || active || msg.activities?.length || !!msg.drafts?.length) && !waiting && <WorkActivity msg={msg} />}
        {msg.approval && (waiting || msg.streaming) && <ApprovalCard key={msg.approval.requestId} approval={msg.approval} />}
        {!msg.streaming && shortcuts.length > 0 && <div className="output-links">
          {shortcuts.slice(0, 3).map(file => <button key={file.path} className="btn" title={file.path}
            onClick={() => store.openArtifact(file.path)}><Icon name="i-file" />{file.name} · 查看</button>)}
          {shortcuts.length > 3 && <button className="btn" onClick={() => store.setInspTab('out')}>全部 {files.length} 个文件</button>}
        </div>}

        {/* 有待处理的授权时先让人决策，恢复动作等拒绝后再出现 */}
        {msg.failed && !(msg.approval && !msg.approval.resolution) && (
          <Recover messageId={msg.id} tools={msg.tools ?? []} />
        )}

        {(msg.stopped || msg.incomplete) && (
          <div className="stopped">
            <Icon name="i-stop" />
            {msg.incomplete ? '此轮回复未完成' : '已停止生成'}
            {msg.stopped && <button className="btn" onClick={() => store.resume()}>
              继续
            </button>}
          </div>
        )}
        <MessageActions msg={msg} latest={latest} />
      </div>
    </div>
  );
});
