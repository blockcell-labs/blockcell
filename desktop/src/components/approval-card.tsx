import { useState } from 'react';
import { decision } from '../lib/approval';
import { store } from '../lib/store';
import type { Approval } from '../lib/types';
import { Icon } from './icons';

export function ApprovalCard({ approval, remote }: { approval: Approval; remote?: boolean }) {
  const [permissions, showPermissions] = useState(false);
  const decide = (action:'allow'|'deny') => remote ? store.controlRemote(action,approval.requestId) : store.resolveApproval(approval.requestId,action);
  const title = approval.title ?? approval.tool;
  if (approval.resolution) return <div className="approval-receipt">{title} · {decision(approval)}</div>;
  const details = [approval.command, ...(approval.details ?? [])].filter(Boolean).join('\n\n');
  return <div className="approve">
    <div className="approve-head">
      <span className="warn"><Icon name="i-shield" /></span>
      <b>允许{title}？</b>{approval.program && <strong>{approval.program}</strong>}
    </div>
    <div className="approve-body">
      {approval.testTarget && <p>请求声明的测试目标：{approval.testTarget}</p>}
      {!!approval.paths?.length && <div className="cmd paths">{approval.paths.join('\n')}</div>}
      {approval.elevated && <b className="approval-risk">请求扩大执行权限，可能超出工作区限制。</b>}
      <p className="why">{approval.why}</p>
      {!!approval.scope.length && <div className="scope">{approval.scope.map(item => <span className="tag" key={item}>{item}</span>)}</div>}
      {details && <details>
        <summary>{approval.command ? '查看命令与详情' : '查看操作详情'}</summary>
        <pre className="cmd">{details}</pre>
        <button className="btn ghost" onClick={async () => {
          try { await navigator.clipboard.writeText(approval.command || details); store.toast('已复制显示内容'); }
          catch { store.toast('请手动选择并复制'); }
        }}>{approval.command ? '复制命令' : '复制显示内容'}</button> 已识别的敏感值会被隐藏
      </details>}
    </div>
    <div className="approve-foot">
      {store.isLive && !remote && <button className="btn ghost" aria-expanded={permissions} onClick={() => showPermissions(!permissions)}>调整权限</button>}
      <button className="btn danger" disabled={store.permissionBusy} onClick={() => decide('deny')}>拒绝</button>
      <button className="btn primary" title={approval.hint} disabled={store.permissionBusy} onClick={() => decide('allow')}>允许一次</button>
    </div>
    {permissions && <div className="approve-foot">本会话后续操作将无需逐项确认。
      <button className="btn danger" disabled={store.permissionBusy} onClick={() => store.resolveApproval(approval.requestId, 'full_access')}>开启完全访问</button>
    </div>}
  </div>;
}
