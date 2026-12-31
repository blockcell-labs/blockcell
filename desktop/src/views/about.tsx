import { PageActions } from '../components/page-actions';
import { useEffect, useState } from 'react';
import { API } from '../lib/api';
import { copyText } from '../lib/clipboard';
import { formatDuration } from '../lib/format';
import { store, useApp } from '../lib/store';
import { isTauri } from '../lib/tauri';
import { bindings } from '../shell/use-shortcuts';

const connections = { ready: '已连接', error: '连接失败', connecting: '连接中', demo: '演示模式' };

export function AboutView() {
  const app = useApp();
  const section = app.filters.about;
  const [uptime, setUptime] = useState<number>();
  useEffect(() => {
    setUptime(undefined);
    if (app.conn !== 'ready') return;
    let active = true;
    void API.health().then(health => { if (active) setUptime(health.uptime_secs); }).catch(() => undefined);
    return () => { active = false; };
  }, [app.conn, app.apiBase]);
  useEffect(() => {
    if (section) document.getElementById(`about-${section}`)?.scrollIntoView({ block: 'start' });
  }, [section, app.filterSeq]);

  const version = app.health?.version ?? '';
  const diagnostic = [
    ['运行环境', isTauri() ? '桌面端' : '浏览器'],
    ['网关状态', connections[app.conn]],
    ['服务版本', /^v?\d+\.\d+\.\d+(?:-\d+)?$/.test(version) ? version : '未知'],
  ];
  const runtime = [...diagnostic, ['当前模型', store.modelLabel], ['智能体', app.agentId],
    ['网关运行时间（打开页面时）', typeof uptime === 'number' ? formatDuration(uptime * 1000) : '—']];

  return <section className="view help-view">
    <div className="panel" id="about-runtime">
      <div className="panel-head"><b>运行信息</b>
        <PageActions><button className="btn" onClick={() => void copyText(diagnostic.map(row => row.join('：')).join('\n'), '诊断摘要')}>复制诊断摘要</button></PageActions>
      </div>
      <div className="panel-body">
        {runtime.map(([label, value]) => <div className="shortcut-row" key={label}><span>{label}</span><b>{value}</b></div>)}
        <p className="hint">诊断摘要只包含运行环境、网关状态和服务版本。</p>
        {app.conn === 'error' && app.live && <button className="btn" onClick={() => void store.retryGateway()}>重试连接</button>}
      </div>
    </div>
    <div className="panel" id="about-start">
      <div className="panel-head"><b>快速上手</b></div>
      <div className="panel-body">
        <p>首次使用可在向导中填写 API 地址、密钥和模型 ID，或选择本地模型。测试成功后自动保存并重启本地网关。</p>
        <div className="help-actions">
          {Object.entries({ model: '配置模型', appearance: '外观偏好', desktop: '系统集成' }).map(([group, label]) =>
            <button key={group} className="btn" onClick={() => {
              if (group === 'model') return store.openModelSetup();
              store.setView('settings'); store.setFilter('settings', group);
            }}>{label}</button>)}
          <button className="btn" onClick={() => store.setPalette(true)}>打开命令面板</button>
        </div>
      </div>
    </div>
    <div className="panel" id="about-shortcuts">
      <div className="panel-head"><b>应用内快捷键</b></div>
      <div className="panel-body">{bindings.map(binding => <div className="shortcut-row" key={binding.kbd}>
        <span>{binding.label}</span><kbd>{binding.kbd}</kbd>
      </div>)}</div>
    </div>
  </section>;
}
