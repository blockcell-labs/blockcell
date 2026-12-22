import { Icon } from '../components/icons';
import { store, useApp } from '../lib/store';
import { NAV } from '../lib/nav';
import { shortcuts } from './use-shortcuts';
import { isTauri as inNativeWindow } from '../lib/tauri';

export function TitleBar() {
  const app = useApp();
  const workspace = app.pluginWorkspace;
  const themeAction = app.theme === 'dark' ? '切到浅色' : '切到深色';
  const { badge, urgent, running } = store.activity;
  const label = NAV.find((n) => n.id === app.view)?.label ?? '会话';
  const isTauri = inNativeWindow();

  return (
    /*
      data-tauri-drag-region="deep" 是 Tauri 真正认的拖拽声明：
      - 点击标题栏任意空白/文字都能拖窗口（deep = 整棵子树生效）
      - 双击在 macOS 上切换最大化（Tauri 自带 drag.js 处理，mouseup 时触发）
      - 按钮是 clickable 元素，drag.js 会跳过它们，所以点按钮不会变成拖窗
      注意别用 `-webkit-app-region: drag` —— 那是 Electron 的 API，Tauri 不读。
    */
    <header className="titlebar" data-tauri-drag-region="deep" data-tip-inline={workspace ? '' : undefined}>
      {/* Tauri 下用系统红绿灯（titleBarStyle: Overlay），浏览器里才画装饰灯 */}
      {!isTauri && (
        <div className="traffic">
          <i />
          <i />
          <i />
        </div>
      )}
      {isTauri && <div style={{ width: 58 }} />}

      <div className="tb-brand">
        <span className="mark">
          <Icon name="i-cell" />
        </span>
        <span className="tb-name">
          BLOCK<b>CELL</b>
        </span>
      </div>

      <span className="tb-sep" />

      <div className="tb-history">
        {(['back', 'forward'] as const).map(direction => {
          const action = shortcuts[direction];
          return <button key={direction} className="tb-icon" aria-label={action.label}
            data-tip={`${action.label} ${action.kbd}`} disabled={!app[`${direction}Views`].length} onClick={action.run}>
            <Icon name="i-chev-r" />
          </button>;
        })}
      </div>

      <div className="tb-crumb">
        <Icon name="i-folder" />
        <span title={store.workspaceLabel}>{store.workspaceLabel}</span>
        <Icon name="i-chev-r" style={{ width: 11, height: 11 }} />
        <strong>{label}</strong>
      </div>

      <div className="tb-right">
        <button className="cmd-btn" onClick={() => store.setPalette(true)} data-tip="命令面板 ⌘K">
          <Icon name="i-search" />
          <span>搜索或执行命令</span>
          <span className="kbd">⌘K</span>
        </button>

        {workspace && <>
          <button className="tb-icon" data-tip="独立窗口打开" aria-label="独立窗口打开" disabled={!workspace.ready}
            onClick={() => void store.detachPlugin()}>
            <Icon name="i-ext" />
          </button>
          {workspace.item.manifest.commands?.some(command => command.id === 'settings') && (
            <button className="tb-icon" data-tip="插件设置" aria-label="插件设置" disabled={!workspace.ready}
              onClick={() => void store.runPluginCommand('settings')}>
              <Icon name="i-settings" />
            </button>
          )}
        </>}

        <button
          className="tb-icon"
          data-tip="工作动态 ⌘⇧T"
          aria-label={badge ? `工作动态，${badge} 条未读或待处理` : running ? '工作动态，有任务进行中' : '工作动态'}
          aria-controls="tray-panel"
          onClick={() => store.setTray(!app.tray)}
          aria-expanded={app.tray}
        >
          <Icon name="i-bell" />
          {badge > 0 ? <span className={`dot${urgent ? ' urgent' : ''}`}>{badge > 99 ? '99+' : badge}</span> :
            running && <span className="dot running"/>}
        </button>

        <button
          className="tb-icon"
          data-tip={themeAction}
          aria-label={themeAction}
          onClick={() => store.toggleTheme()}
        >
          <Icon name={app.theme === 'dark' ? 'i-sun' : 'i-moon'} />
        </button>

      </div>
    </header>
  );
}
