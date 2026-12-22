export function previewLabels(kind, container) {
  if (kind.startsWith('project')) return;
  if (kind === 'search') {
    const hint = container.querySelector('section > p');
    if (hint) hint.textContent = '输入任意关键词查看示例，无需授权。';
    return;
  }
  const status = container.querySelector('[role="status"]');
  if (!status) return;
  const observer = new MutationObserver(() => {
    if (status.textContent === '已保存到当前工作区') status.textContent = '已临时保存，关闭试用窗口后清空';
  });
  observer.observe(status, { childList: true });
  return () => observer.disconnect();
}

export function previewCapabilities(kind) {
  const data = new Map();
  let closed = false;
  function check() {
    if (closed) throw Error('试用已结束');
  }
  function dispose() {
    closed = true;
    data.clear();
  }
  const capabilities = { dispose };
  function mockStatus(server) {
    check();
    if (server !== 'locknote') throw Error('未声明此服务');
    return 'connected';
  }
  if (kind === 'board') capabilities.storage = Object.freeze({
    async get(key) { check(); return data.get(key) ?? null; },
    async set(key, value) { check(); data.set(key, value); },
    async delete(key) { check(); data.delete(key); },
  });
  if (kind === 'search') capabilities.mcp = Object.freeze({
    async getStatus(server) { return mockStatus(server); },
    async requestAccess(server) { return mockStatus(server); },
    async reconnect() { throw Error('预览不能连接真实服务'); },
    async openSettings() { throw Error('预览不能修改服务配置'); },
    onStatusChange(server) { mockStatus(server); return { dispose() {} }; },
    async call(server, tool, args) {
      check();
      if (server !== 'locknote' || tool !== 'search_notes' || typeof args?.query !== 'string') throw Error('试用不支持此操作');
      return `模拟结果 · ${args.query.slice(0, 256)}\n示例笔记：周五整理读书摘录与下周计划。\n未连接 Locknote，也未读取真实笔记。`;
    },
  });
  if (!capabilities.storage && !capabilities.mcp) throw Error('未知试用样例');
  return capabilities;
}
