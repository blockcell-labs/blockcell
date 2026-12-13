/**
 * 设置页用的两种行内控件。
 *
 * 单独成文件是为了让 `views/settings.tsx` 与 `views/settings-panels.tsx` 都能用，
 * 又不必互相 import（互相 import 会形成循环，模块初始化顺序一变组件就是 undefined）。
 */
import type { ReactNode } from 'react';

/** 开关：`aria-pressed` + 原生 disabled，视觉状态全在 CSS 里 */
export function Switch({
  on,
  onToggle,
  disabled,
  label,
}: {
  on: boolean;
  onToggle: () => void;
  disabled?: boolean;
  label?: string;
}) {
  return (
    <button
      className={`switch${on ? ' on' : ''}`}
      aria-pressed={on}
      aria-label={label}
      disabled={disabled}
      onClick={onToggle}
    />
  );
}

/** 一行设置：左标题+说明，右控件 */
export function SettingRow({
  title,
  desc,
  right,
}: {
  title: string;
  desc: string;
  right: ReactNode;
}) {
  return (
    <div className="set-row">
      <div className="s-txt">
        <b>{title}</b>
        <span>{desc}</span>
      </div>
      {right}
    </div>
  );
}
