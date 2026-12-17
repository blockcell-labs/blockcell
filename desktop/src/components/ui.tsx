/**
 * 交互细节的公共件：骨架屏、错误条、空状态、行内转圈、确认框、模态。
 *
 * 这些件只负责"怎么呈现"，不碰数据 —— 数据由 store 给。
 * 三处一致性要求：骨架屏的形状要接近真实内容、错误条必须带重试、危险确认默认焦点在取消。
 */
import type { ReactNode } from 'react';
import { useDialogFocus } from './focus';
import { Icon, type IconName } from './icons';
import { store, useApp } from '../lib/store';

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
          {sub && <span>{sub}</span>}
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
  const app = useApp();
  const confirm = app.confirm;
  const ref = useDialogFocus(!!confirm, () => store.resolveConfirm(false));

  if (!confirm) return null;

  return (
    <div
      className="modal-backdrop"
      onMouseDown={(e) => e.target === e.currentTarget && store.resolveConfirm(false)}
    >
      <div className="modal confirm" role="alertdialog" aria-modal="true" aria-label={confirm.title} tabIndex={-1} ref={ref}>
        <div className="modal-head">
          <b>{confirm.title}</b>
        </div>
        <div className="modal-body">
          <p className="confirm-body">{confirm.body}</p>
        </div>
        <div className="modal-foot">
          <span className="spacer" />
          <button className="btn" data-initial-focus={confirm.danger || undefined} onClick={() => store.resolveConfirm(false)}>
            取消
          </button>
          <button
            className={`btn ${confirm.danger ? 'danger-solid' : 'primary'}`}
            data-initial-focus={!confirm.danger || undefined}
            onClick={() => store.resolveConfirm(true)}
          >
            {confirm.confirmLabel}
          </button>
        </div>
      </div>
    </div>
  );
}
