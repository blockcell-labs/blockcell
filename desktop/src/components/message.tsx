import { memo, useState } from 'react';
import { Icon, type IconName } from './icons';
import { Markdown } from './markdown';
import { store } from '../lib/store';
import { dirOf } from '../lib/format';
import type { Approval, ApprovalResolution, ChatMessage, ToolCall } from '../lib/types';

const TOOL_ICON: Record<string, IconName> = {
  web_search: 'i-search',
  file_ops: 'i-file',
  shell_run: 'i-term',
  send_mail: 'i-mail',
  cron_create: 'i-clock',
  db_query: 'i-db',
};

const STATUS_PILL: Record<ToolCall['status'], { cls: string; label: string }> = {
  run: { cls: 'run', label: '执行中' },
  ok: { cls: 'idle', label: '完成' },
  fail: { cls: 'bad', label: '失败' },
  rejected: { cls: 'wait', label: '未执行' },
  cancelled: { cls: 'idle', label: '已取消' },
  unknown: { cls: 'wait', label: '结果未确认' },
};

function ToolCard({ tool }: { tool: ToolCall }) {
  const [open, setOpen] = useState(false);
  const icon = TOOL_ICON[tool.name] ?? 'i-zap';
  const pill = STATUS_PILL[tool.status];
  return (
    <div className={`card${open ? ' open' : ''}${tool.status === 'fail' ? ' fail' : ''}`}>
      <button className="card-head" onClick={() => setOpen((v) => !v)} aria-expanded={open}>
        <span className="tool-ico">
          <Icon name={icon} />
        </span>
        <span className="tool-name">{tool.name}</span>
        <span className="tool-args">{tool.args}</span>
        <span className="spacer" />
        <span className={`pill ${pill.cls}`} style={{ height: 17, fontSize: 9.5 }}>
          {pill.label}
        </span>
        {tool.duration && <span className="dur">{tool.duration}</span>}
        <Icon name="i-chev-d" className="ico chev" />
      </button>
      {/* 折叠态只给人话摘要，展开才看原始内容 */}
      <div className="card-sum">{tool.summary}</div>
      {open && <div className="card-body">
        {tool.body && <pre className="code">{tool.body}</pre>}
        <div className="kv">
          <div className="kv-row">
            <span>工具</span>
            <b>{tool.name}</b>
          </div>
          {tool.environment && <div className="kv-row"><span>执行环境</span><b>{tool.environment}</b></div>}
          <div className="kv-row">
            <span>参数</span>
            <b>{tool.args || '未提供'}</b>
          </div>
          {tool.duration && (
            <div className="kv-row">
              <span>耗时</span>
              <b>{tool.duration}</b>
            </div>
          )}
        </div>
      </div>}
    </div>
  );
}

function ApprovalCard({ approval }: { approval: Approval }) {
  const resolved = approval.resolution;
  const kind: ApprovalResolution | undefined = resolved;
  return (
    <div className={`approve${resolved ? ' resolved' : ''}`}>
      <div className="approve-head">
        <span className="warn">
          <Icon name="i-shield" />
        </span>
        <b>{approval.tool} 需要授权</b>
        <span>{approval.requestId}</span>
      </div>
      <div className="approve-body">
        <p className="why">{approval.why}</p>
        {/* 真实 confirm_request 只带 paths（受影响路径），命令预览是桌面扩展字段 */}
        {approval.command ? <div className="cmd">{approval.command}</div> : null}
        {approval.paths?.length ? (
          <div className="cmd paths">
            {approval.paths.map((p) => (
              <div key={p}>{p}</div>
            ))}
          </div>
        ) : null}
        <div className="scope">
          {approval.scope.map((s) => (
            <span className="tag" key={s}>
              {s}
            </span>
          ))}
        </div>
      </div>
      <div className="approve-foot">
        <button className="btn primary" disabled={store.permissionBusy} onClick={() => store.resolveApproval(approval.requestId, 'allow')}>
          允许一次
        </button>
        {store.isLive && <button className="btn" disabled={store.permissionBusy} onClick={() => store.resolveApproval(approval.requestId, 'full_access')}>
          开启完全访问
        </button>}
        <button className="btn danger" disabled={store.permissionBusy} onClick={() => store.resolveApproval(approval.requestId, 'deny')}>
          拒绝
        </button>
        <span className="hint">{approval.hint}</span>
        <span className={`result ${kind === 'deny' ? 'no' : 'ok'}`}>
          <Icon name={kind === 'deny' ? 'i-x' : 'i-check'} />
          {kind === 'deny'
            ? '已拒绝 · 未执行'
            : kind === 'full_access'
              ? '已通过完全访问授权'
              : '已允许一次 · 正在继续'}
        </span>
      </div>
    </div>
  );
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

async function copyText(text: string): Promise<void> {
  try {
    await navigator.clipboard.writeText(text);
    store.toast('已复制');
  } catch {
    store.toast('无法访问剪贴板，请手动复制');
  }
}

export const MessageRow = memo(function MessageRow({ msg }: { msg: ChatMessage }) {
  const copy = msg.text && (
    <button className="copy-message" onClick={() => void copyText(msg.text)}>复制消息</button>
  );
  if (msg.role === 'user') {
    return (
      <div className="msg user">
        <div className="msg-body">
          <p>{msg.text}</p>
          {msg.refs?.filter(ref => ref.kind === 'file' && ref.path).map(ref => (
            <div className="ctx-chip" key={ref.id} title={ref.path}><Icon name="i-clip" /><span>{ref.name}</span></div>
          ))}
        </div>
        {copy}
      </div>
    );
  }

  return (
    <div className="msg ai">
      <div className="av">
        <Icon name="i-cell" />
      </div>
      <div className="msg-body">
        <div className="msg-head">
          <span className="who">BlockCell</span>
          {msg.meta && <span className="meta">{msg.meta}</span>}
          <span className="time">{msg.time}</span>
          {copy}
        </div>

        {msg.text.trim() ? <Markdown text={msg.text} /> : null}

        {msg.plan && msg.plan.length > 0 && (
          <ul className="plan">
            {msg.plan.map((step) => (
              <li key={step.n}>
                <span className="n">{step.n}</span>
                <span>
                  <b>{step.title}</b> · {step.desc}
                </span>
              </li>
            ))}
          </ul>
        )}

        {msg.tools?.map((tool) => <ToolCard key={tool.id} tool={tool} />)}

        {msg.approval && <ApprovalCard approval={msg.approval} />}

        {msg.artifact && (
          <div className="artifact">
            <span className="f-ico">
              <Icon name="i-sheet" />
            </span>
            <div className="f-txt">
              <b>{msg.artifact.name}</b>
              <span>{msg.artifact.meta}</span>
            </div>
            <button
              className="icon-btn"
              title={msg.artifact.path ? '在文件页打开所在目录' : '这条产出没有记录路径'}
              disabled={!msg.artifact.path}
              onClick={() => {
                const path = msg.artifact?.path;
                if (!path) return;
                store.setView('files');
                void store.openDir(dirOf(path));
              }}
            >
              <Icon name="i-folder" />
            </button>
            <button
              className="icon-btn"
              title={msg.artifact.path ? '复制路径' : '复制文件名'}
              onClick={() => {
                const text = msg.artifact?.path ?? msg.artifact?.name ?? '';
                void copyText(text);
              }}
            >
              <Icon name="i-clip" />
            </button>
          </div>
        )}

        {/* 有待处理的授权时先让人决策，恢复动作等拒绝后再出现 */}
        {msg.failed && !(msg.approval && !msg.approval.resolution) && (
          <Recover messageId={msg.id} tools={msg.tools ?? []} />
        )}

        {msg.stopped && (
          <div className="stopped">
            <Icon name="i-stop" />
            已停止生成
            <button className="btn" onClick={() => store.resume()}>
              继续
            </button>
          </div>
        )}
      </div>
    </div>
  );
});
