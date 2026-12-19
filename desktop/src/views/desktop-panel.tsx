import { Dropdown } from '../components/Dropdown';
import { useEffect, useRef, useState } from 'react';
import { SettingRow, Switch } from '../components/fields';
import { Busy, LoadError } from '../components/ui';
import { desktopSettings, isTauri, type DesktopChange, type DesktopSettings, type WakeKey } from '../lib/tauri';

export function DesktopPanel() {
  const [settings, setSettings] = useState<DesktopSettings | null>(null);
  const [error, setError] = useState('');
  const [busy, setBusy] = useState(false);
  const sequence = useRef(0);

  async function update(change?: DesktopChange) {
    const request = ++sequence.current;
    setBusy(true);
    setError('');
    try {
      const result = await desktopSettings(change);
      if (request === sequence.current) setSettings(result);
    } catch (reason) {
      if (request === sequence.current) setError(String(reason));
    } finally {
      if (request === sequence.current) setBusy(false);
    }
  }

  useEffect(() => {
    if (isTauri()) void update();
    return () => { sequence.current++; };
  }, []);

  return (
    <div className="panel" id="set-desktop">
      <div className="panel-head"><b>系统集成</b><span>仅本机 · 独立于网关配置</span></div>
      <div className="panel-body">
        {!isTauri() && <p className="hint">请在原生桌面窗口中管理快捷键、登录项与系统提醒。</p>}
        {busy && !settings && <Busy label="读取桌面设置…" />}
        {error && <LoadError message={error} retryLabel="刷新状态" onRetry={() => void update()} />}
        {settings && <>
          <SettingRow title="全局唤起" desc={settings.shortcut !== 'off' && !settings.shortcutActive
            ? '注册失败，可能已被占用，请更换组合或重试' : '从其他应用唤起主窗口'} right={
            <Dropdown variant="standard" label="全局唤起" disabled={busy} value={settings.shortcut}
              choose={value => void update({ key: 'shortcut', value: value as WakeKey })} items={[
                { value: 'off', label: '关闭' }, { value: 'optionSpace', label: '⌥ Space' }, { value: 'optionShiftSpace', label: '⌥ ⇧ Space' },
              ]} />
          } />
          {settings.shortcut !== 'off' && !settings.shortcutActive && (
            <button className="btn" disabled={busy} onClick={() => void update({ key: 'shortcut', value: settings.shortcut })}>重试注册</button>
          )}
          <SettingRow title="登录时启动" desc={settings.autostart === null ? '无法读取登录项，请检查系统设置' : '使用当前用户的登录项'} right={
            <Switch label="登录时启动" on={settings.autostart === true} disabled={busy || settings.autostart === null}
              onToggle={() => void update({ key: 'autostart', value: !settings.autostart })} />
          } />
          <SettingRow title="关窗后继续运行" desc={!settings.tray ? '托盘不可用，关窗将退出' : settings.background
            ? '关闭窗口时隐藏到托盘，⌘Q 退出' : '关闭窗口将退出应用并停止本地网关'} right={
            <Switch label="关窗后继续运行" on={settings.tray && settings.background} disabled={busy || !settings.tray}
              onToggle={() => void update({ key: 'background', value: !settings.background })} />
          } />
          <SettingRow title="后台审批提醒" desc={settings.tray ? '只提醒有新审批，不包含内容。实际投递取决于系统通知设置' : '托盘不可用，请在应用内查看审批'} right={
            <Switch label="后台审批提醒" on={settings.tray && settings.notifications} disabled={busy || !settings.tray}
              onToggle={() => void update({ key: 'notifications', value: !settings.notifications })} />
          } />
          <SettingRow title="后台定时提醒" desc="窗口不在前台时，通知所有智能体的新提醒，不展示名称或正文。实际投递取决于系统通知设置。" right={
            <Switch label="后台定时提醒" on={!!settings.cronNotifications} disabled={busy || settings.cronNotifications === undefined}
              onToggle={() => void update({ key:'cronNotifications', value:!settings.cronNotifications })} />
          } />
          <button className="btn ghost" disabled={busy} onClick={() => void update()}>刷新系统状态</button>
        </>}
      </div>
    </div>
  );
}
