import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import { copyText } from '../lib/clipboard';
import { store } from '../lib/store';
import { isTauri } from '../lib/tauri';
import type { BootStage } from '../lib/ws-gateway';
import { redact } from '../lib/approval';

const stages = {
  init: [10, '正在初始化'],
  check: [25, '正在检查本地服务'],
  spawn: [45, '正在启动本地服务'],
  health: [70, '正在检查服务状态'],
  socket: [85, '正在建立连接'],
  prepare: [95, '正在加载会话和设置'],
  ready: [100, '启动完成'],
} as const;

function advice(error: string) {
  if (error.includes('没有可用的模型供应商')) {
    const setup = /^Win/i.test(navigator.platform)
      ? '在 PowerShell 中用当前桌面 EXE 加上 setup --channel none 参数重新配置'
      : '运行 blockcell setup --channel none 重新配置';
    return `请检查 config.json5 中的模型、供应商和 API 密钥。也可${setup}，再重试连接。`;
  }
  if (/鉴权|令牌|4401|unauthorized/i.test(error)) return '网关鉴权失败，请检查访问令牌后重试。';
  if (/配置|load config|parse config/i.test(error)) return '无法读取网关配置，请检查 config.json5 的格式和字段后重试。';
  if (/文件不存在|找不到 blockcell|no such file/i.test(error)) return '找不到网关程序，请检查应用是否安装完整。';
  if (/端口.*占用|找不到可用端口|address already in use/i.test(error)) return '本地端口不可用，请检查端口占用后重试。';
  if (/超时|没有就绪|没有响应|timed? out/i.test(error)) return '服务响应超时，请稍后重试。';
  if (/提前退出/.test(error)) return '本地服务意外退出，请重试。若仍然失败，请检查启动日志。';
  if (/健康检查/.test(error)) return '网关健康检查未通过，请确认服务已就绪后重试。';
  return '无法连接到网关，请检查服务状态后重试。';
}

async function openLogs() {
  try {
    const { invoke } = await import('@tauri-apps/api/core');
    await invoke('open_gateway_logs');
  } catch (error) {
    store.toast(error === '尚未生成日志目录' ? error : '无法打开日志目录');
  }
}

type ProgressProps = { stage: BootStage | null; retrying: boolean; setStarting: (starting: boolean) => void };

function StartupProgress({ stage, retrying, setStarting }: ProgressProps) {
  const [elapsed, setElapsed] = useState(0);
  const [width, setWidth] = useState(0);
  const [target, label] = stages[stage ?? 'ready'];
  const firstFrame = useRef<number | undefined>(undefined);
  const progress = useRef(0);
  useLayoutEffect(() => {
    const from = progress.current;
    const reduced = window.matchMedia('(prefers-reduced-motion: reduce)').matches;
    let start: number | undefined;
    let frame: number;
    function advance(now: number) {
      firstFrame.current ??= now;
      start ??= now;
      const duration = Math.max(100, 200 - (start - firstFrame.current));
      const fraction = Math.min(1, (now - start) / duration);
      progress.current = from + (target - from) * fraction;
      setWidth(reduced && fraction < 1 ? from : Math.floor(progress.current));
      if (fraction < 1) frame = requestAnimationFrame(advance);
      else if (target === 100) frame = requestAnimationFrame(() => setStarting(false));
    }
    frame = requestAnimationFrame(advance);
    return () => cancelAnimationFrame(frame);
  }, [target, setStarting]);
  useEffect(() => {
    const timers = [3000, 8000].map(ms => window.setTimeout(() => setElapsed(ms), ms));
    return () => timers.forEach(timer => window.clearTimeout(timer));
  }, []);
  const slow = stage === 'prepare' ? '会话和设置仍在加载，请稍候' : stage === 'socket' ? '正在等待连接，请稍候' : '服务仍在启动，请稍候';
  const text = retrying ? '连接中断，正在自动重试' : stage && elapsed >= 3000 ? slow : label;
  return <section className="boot-content">
    <img width="56" height="56" src="./favicon.svg" alt="" />
    <h1>BlockCell</h1>
    <div className="boot-track" role="progressbar" aria-label="启动进度" aria-valuenow={width} aria-valuetext={label}>
      <span style={{ width: `${width}%` }} />
    </div>
    <p role="status">{text}</p>
    {elapsed >= 8000 && <details><summary>查看启动详情</summary>
      <p>当前阶段：{label}</p>
      {isTauri() && <button className="btn" onClick={openLogs}>打开日志目录</button>}
    </details>}
  </section>;
}

export function BootScreen({ stage, error, retrying, setStarting }: ProgressProps & { error: string }) {
  const safeError = redact(error.replace(/(\w+:\/\/)[^/\s]+@/g, '$1[已隐藏]@'))
    .replace(/\/(Users|home)\/[^/\s]+/g, '~').slice(0, 600);
  const detail = `失败阶段：${stages[stage ?? 'ready'][1]}\n${safeError}`;
  return <main className="boot-screen">
    {error ? <section className="boot-content boot-error">
      <h1>BlockCell 启动失败</h1>
      <p role="alert">{advice(error)}</p>
      <div className="boot-actions">
        <button className="btn primary" onClick={() => void store.retryGateway()}>重试连接</button>
        {isTauri() && <button className="btn" onClick={openLogs}>打开日志目录</button>}
      </div>
      <details><summary>查看启动详情</summary>
        <pre>{detail}</pre>
        <button className="btn" onClick={() => void copyText(detail, '启动详情')}>复制详情</button>
      </details>
    </section> : <StartupProgress stage={stage} retrying={retrying} setStarting={setStarting} />}
  </main>;
}
