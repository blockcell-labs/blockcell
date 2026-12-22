/**
 * 交互细节的公共件：骨架屏、错误条、空状态、行内转圈、确认框、模态。
 *
 * 这些件只负责"怎么呈现"，不碰数据 —— 数据由 store 给。
 * 三处一致性要求：骨架屏的形状要接近真实内容、错误条必须带重试、危险确认默认焦点在取消。
 */
import { useState, type ReactNode } from 'react';
import { useDialogFocus } from './focus';
import { PluginBadge } from '../plugins/plugin-icon';
import { PluginTechnical } from '../plugins/technical';
import { localAccess, permissionGroups } from '../plugins/catalog-model';
import { Icon, type IconName } from './icons';
import { store, useApp, type ConfirmState } from '../lib/store';

/* ---------------- 骨架屏 ---------------- */

/**
 * 一行灰色占位。`rows` 控制数量，`height` 是每块高度。
 * 用 CSS 变量控制动画，reduced-motion 下自动静止（见 tokens.css）。
 */
export function Skeleton({
  rows = 3,
  height = 58,
  gap = 8,
}: {
  rows?: number;
  height?: number;
  gap?: number;
}) {
  return (
    <div className="sk-wrap" style={{ gap }} aria-hidden="true">
      {Array.from({ length: rows }, (_, i) => (
        <div className="sk" key={i} style={{ height }} />
      ))}
    </div>
  );
}

/** 表格骨架：列数固定，撑住表头下面的空白 */
export function SkeletonRows({ rows = 6 }: { rows?: number }) {
  return (
    <div aria-hidden="true">
      {Array.from({ length: rows }, (_, i) => (
        <div className="sk-row" key={i}>
          <div className="sk" style={{ height: 12, width: '28%' }} />
          <div className="sk" style={{ height: 12, width: '12%' }} />
          <div className="sk" style={{ height: 12, width: '14%' }} />
          <div className="sk" style={{ height: 12, width: '24%' }} />
        </div>
      ))}
    </div>
  );
}

/* ---------------- 错误条 ---------------- */

/** 加载失败：说清哪一步失败 + 一个明确的重试入口，不让人只能刷新整页 */
export function LoadError({
  message,
  onRetry,
  retrying,
  retryLabel = '重试',
}: {
  message: string;
  onRetry: () => void;
  retrying?: boolean;
  retryLabel?: string;
}) {
  return (
    <div className="load-error" role="alert">
      <Icon name="i-shield" />
      <span className="le-txt">{message}</span>
      <button className="btn" onClick={onRetry} disabled={retrying}>
        {retrying ? '重试中…' : retryLabel}
      </button>
    </div>
  );
}

/* ---------------- 空状态 ---------------- */

export function Empty({
  icon = 'i-tray',
  title,
  hint,
  action,
}: {
  icon?: IconName;
  title: string;
  hint?: string;
  action?: ReactNode;
}) {
  return (
    <div className="blank" role="status">
      <span className="b-ico">
        <Icon name={icon} />
      </span>
      <b>{title}</b>
      {hint && <p>{hint}</p>}
      {action}
    </div>
  );
}

export function PageLoading({ label }: { label: string }) {
  return <div className="page-loading"><span role="progressbar" aria-label={`加载${label}`} /></div>;
}

/* ---------------- 行内转圈 ---------------- */

export function Busy({ label }: { label?: string }) {
  return (
    <span className="busy" role="status">
      <i className="spin" />
      {label}
    </span>
  );
}

/* ---------------- 模态 ---------------- */

export function Modal({
  title,
  sub,
  children,
  footer,
  onClose,
  width = 460,
}: {
  title: string;
  sub?: string;
  children: ReactNode;
  footer?: ReactNode;
  onClose: () => void;
  width?: number;
}) {
  const ref = useDialogFocus(true, onClose);

  return (
    <div className="modal-backdrop" onMouseDown={(e) => e.target === e.currentTarget && onClose()}>
      <div className="modal" style={{ width }} role="dialog" aria-modal="true" aria-label={title} tabIndex={-1} ref={ref}>
        <div className="modal-head">
          <b>{title}</b>
          {sub && <span title={sub}>{sub}</span>}
          <button className="icon-btn" onClick={onClose} aria-label="关闭" data-skip-focus>
            <Icon name="i-x" />
          </button>
        </div>
        <div className="modal-body">{children}</div>
        {footer && <div className="modal-foot">{footer}</div>}
      </div>
    </div>
  );
}

/* ---------------- 确认框宿主 ---------------- */

/**
 * 由 store.confirmDialog() 驱动。危险操作的初始焦点在「取消」上 ——
 * 回车不该顺手删掉东西。
 */
export function ConfirmHost() {
  const { confirm } = useApp();
  return confirm && <Confirmation key={confirm.id ?? confirm.title} confirm={confirm} />;
}

function Confirmation({ confirm }: { confirm: ConfirmState }) {
  const cancel = () => store.resolveConfirm('cancel');
  const ref = useDialogFocus(true, cancel);
  const { plugin } = confirm;
  const [enable, setEnable] = useState(plugin?.activation === true);
  const offerActivation = typeof plugin?.activation === 'boolean';
  const groups = plugin ? permissionGroups(plugin.requested ?? plugin.capabilities) : [];
  const local = plugin ? localAccess(plugin.capabilities, plugin.temporary) : [];
  const outbound = plugin?.capabilities.some(name => name.startsWith('http.request:') || name === 'llm.chat');
  const sensitive = plugin?.capabilities.some(name => name.startsWith('mcp.call:') || name === 'clipboard.read' || name === 'dialog.file');
  const focusCancel = confirm.danger || !!plugin || !!confirm.id;

  return (
    <div
      className="modal-backdrop confirm-backdrop"
      onMouseDown={(event) => event.target === event.currentTarget && cancel()}
    >
      <div className="modal confirm" role="alertdialog" aria-modal="true" aria-label={confirm.title} aria-describedby="confirm-content" tabIndex={-1} ref={ref}>
        <div className="modal-head">
          {plugin && <Icon name="i-shield" />}
          <b>{confirm.title}</b>
        </div>
        <div className="modal-body" id="confirm-content">
          {plugin ? (
            <div className="confirm-body">
              <div className="plugin-enable-info">
                <PluginBadge manifest={plugin} size={48} />
                <div><strong>{plugin.name}</strong> · {plugin.version}
                  <div>{plugin.source}{!plugin.local && plugin.author && ` · 作者：${plugin.author}`}</div>
                </div>
              </div>
              {plugin.local && !plugin.temporary && <p>{plugin.adapted ? '此项目包含原插件代码，请确认你信任原始来源。' : '这是你在本机创建的插件，请确认运行所需的权限。'}</p>}
              {plugin.unsigned && !plugin.local && <p className="plugin-enable-warning">无法验证作者身份。请仅使用你信任的插件，不要输入密码或其他凭据。</p>}
              {groups.length > 0 && <div className="plugin-permission-list">
                <b>{plugin.temporary ? '本次预览请求访问' : confirm.title === '更新插件' ? '本次需确认的权限' : '运行所需权限'}</b>
                {groups.map(group => <div key={group.keys[0]} className="plugin-permission-row">
                  {group.keys.length > 2 && (!plugin.unsigned || plugin.local)
                    ? <details><summary>{group.title} · 查看明细</summary><p>{group.detail}</p></details>
                    : <div><strong>{group.title}</strong><p>{group.detail}</p></div>}
                </div>)}
                <p>{plugin.temporary ? '允许后会连接真实服务。关闭预览即清除临时授权和插件私有数据，不影响正式安装。' : '仅在当前工作区授权，可在插件详情中随时调整。'}</p>
              </div>}
              {outbound && sensitive && <p className="plugin-enable-warning">此插件既能读取你的数据，也能向外部服务发送内容。请确认你信任它。</p>}
              {local.length > 0 && <ul>{local.map(text => <li key={text}>{text}</li>)}</ul>}
              {confirm.body && <p className="confirm-text">{confirm.body}</p>}
              <PluginTechnical manifest={plugin} digest={plugin.digest}>
                <dt>签名状态</dt><dd>{plugin.unsigned ? '未签名' : plugin.source}</dd>
              </PluginTechnical>
              {offerActivation && <label className="plugin-install-option">
                <input type="checkbox" checked={enable} onChange={event => setEnable(event.target.checked)} />
                {confirm.title === '更新插件' ? '更新后启用' : '安装后启用'}
              </label>}
            </div>
          ) : <p className="confirm-body confirm-text">{confirm.body}</p>}
        </div>
        <div className="modal-foot">
          <span className="spacer" />
          <button className="btn" data-initial-focus={focusCancel || undefined} onClick={cancel}>
            取消
          </button>
          {confirm.alternative && <button className={`btn${confirm.alternativeDanger ? ' danger-solid' : ''}`}
            onClick={() => store.resolveConfirm('alternative')}>{confirm.alternative}</button>}
          <button
            className={`btn ${confirm.danger ? 'danger-solid' : 'primary'}`}
            data-initial-focus={!focusCancel || undefined}
            onClick={() => store.resolveConfirm(offerActivation && enable ? 'installAndEnable' : 'confirm')}
          >
            {plugin?.temporary ? confirm.confirmLabel : offerActivation && enable ? `${confirm.confirmLabel.replace(/插件$/, '')}并启用`
              : `${groups.length ? '同意并' : ''}${confirm.confirmLabel}`}
          </button>
        </div>
      </div>
    </div>
  );
}
