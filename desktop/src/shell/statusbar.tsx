import { Icon } from '../components/icons';
import { store, useApp } from '../lib/store';
import { NAV } from '../lib/nav';

export function StatusBar() {
  const app = useApp();
  const conn = app.conn;
  const dotClass = conn === 'ready' || conn === 'demo' ? '' : conn === 'connecting' ? 'warn' : 'bad';
  const connText =
    conn === 'ready'
      ? '网关已连接'
      : conn === 'demo'
        ? '演示网关'
        : conn === 'connecting'
          ? '正在连接网关'
          : '网关未连接';
  const view = NAV.find((n) => n.id === app.view);
  // 真实网关才有的值用 /v1/health；拿不到的（延迟、token 用量）宁可显示 — 也不编数字
  const model = store.modelLabel;
  const demo = conn === 'demo';
  // 版本号来自网关；没连上时不拿一个假版本号冒充
  const version = app.health?.version;

  return (
    <footer className="statusbar">
      <button
        className="sb-item click"
        title="查看网关详情"
        onClick={() => {
          // 运行信息在「关于」页，比弹一句 toast 有用
          store.setView('about');
          store.setFilter('about', 'runtime');
        }}
      >
        <span className={`dot ${dotClass}`} />
        {connText}
      </button>
      {conn === 'error' && app.live && (
        <button className="sb-item click" title={app.connectionError} onClick={() => void store.retryGateway()}>
          {app.connectionError.includes('鉴权') ? '鉴权失败 · ' : ''}重试连接
        </button>
      )}
      <span className="sb-item">
        <Icon name="i-cpu" />
        <b>{model}</b>
      </span>
      <span className="sb-item">
        <Icon name="i-shield" />
        <b>{store.permissionLabel}</b>
      </span>
      {/*
        延迟与 token 用量网关都没有接口。演示模式摆示例值，真实模式**整项不显示** ——
        留一个恒为 — 的格子只会让人怀疑是坏了。
      */}
      {demo && (
        <>
          <span className="sb-item">
            <Icon name="i-radio" />
            <b>12ms</b>
          </span>
          <span className="sb-item">
            <Icon name="i-zap" />
            <b>8.4K</b> tokens
          </span>
        </>
      )}
      {app.queued > 0 && (
        <span className="sb-item">
          <Icon name="i-clock" />
          队列 <b>{app.queued}</b>
        </span>
      )}

      <span className="spacer" />

      <span className="sb-item">{view?.label}</span>
      <button className="sb-item click" aria-controls="tray-panel" aria-expanded={app.tray} onClick={() => store.setTray(!app.tray)}>
        <Icon name="i-tray" />
        托盘
        {store.totalApprovals > 0 && <b style={{ color: 'var(--rust)' }}>{store.totalApprovals} 待处理</b>}
      </button>
      <span className="sb-item">
        <b>{version ? `v${version}` : 'v—'}</b>
      </span>
    </footer>
  );
}
