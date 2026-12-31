import type { InstalledPackage } from './packages';

const engine = globalThis.navigator?.platform?.startsWith('Win') ? 'WebView2' : 'WebKit';
const labels = {
  ready: '窗口已就绪', failed: '插件初始化失败', timedOut: '启动超时', exited: '运行中异常退出',
  unavailable: `${engine} 未就绪`, searchUnavailable: '搜索授权准备失败', windowUnavailable: '窗口准备失败',
  enabled: '已启用', disabled: '已停用',
};

export interface PluginEvent { at: number; kind: keyof typeof labels; stopped: boolean }
type Health = Pick<InstalledPackage, 'events' | 'enabled' | 'runnable' | 'failures' | 'exits'>;

export function eventLabel(event: PluginEvent) {
  return `${labels[event.kind] ?? '未知状态'}${event.stopped ? ' · 已自动停用' : ''}`;
}

export function recoveryHint(item: Health) {
  if (!item.runnable) return '';
  if (item.failures >= 3 || item.exits >= 3) return '建议先隔离预览，确认正常后再重新启用；若问题出现在更新后，可回滚到上一版。';
  if (!item.enabled) return '';
  switch (item.events?.[0]?.kind) {
    case 'unavailable': return `系统 ${engine} 未就绪，请重启桌面端后重试。本次不计入插件故障。`;
    case 'windowUnavailable': return '窗口准备失败，请刷新插件列表并检查当前工作区后再试。';
    case 'timedOut': return '启动超过 5 秒，请先隔离预览，检查初始化是否在等待耗时操作。';
    case 'failed': return '初始化失败，请通过隔离预览检查入口、视图注册与挂载逻辑。';
    case 'exited': return '窗口异常退出，请先隔离预览，检查是否存在大量渲染或资源占用。';
    default: return '';
  }
}

export function runtimeRepair(item: Health) {
  switch (item.events?.[0]?.kind) {
    case 'timedOut': return '启动超过 5 秒，请排查初始化阻塞，将耗时操作移到视图挂载后。';
    case 'failed': return '插件初始化失败，请排查 activate 入口、视图注册与挂载逻辑。';
    case 'exited': return '插件运行中异常退出，请排查渲染循环、资源占用及清理逻辑。';
    default: return '';
  }
}
