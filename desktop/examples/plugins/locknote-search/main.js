const states = {
  checking: ['正在检查 Locknote…'],
  connecting: ['正在连接 Locknote…'],
  connected: ['输入关键词开始搜索', '可搜索笔记标题、正文或标签。'],
  unconfigured: ['尚未配置 Locknote', '添加本机 Locknote MCP 服务后即可搜索笔记。', '配置服务', 'openSettings'],
  disabled: ['Locknote 服务已停用', '启用服务后即可连接。', '启用服务', 'reconnect'],
  disconnected: ['无法连接到 Locknote', '请确认 Locknote 已启动，并开启了 MCP 服务。', '重新连接', 'reconnect'],
  unauthorized: ['当前智能体没有搜索权限', '请为当前智能体授权 Locknote 的 search_notes 工具。', '设置权限', 'requestAccess'],
  accessRequired: ['允许搜索本机笔记', '仅限只读搜索，可在插件详情中撤销授权。', '授权访问', 'requestAccess'],
  invalidCredentials: ['Locknote 身份验证失败', '请检查服务配置中的凭据。', '检查配置', 'openSettings'],
  invalidEndpoint: ['服务地址不兼容', '仅支持本机 127.0.0.1 的 HTTP /mcp 地址。', '检查配置', 'openSettings'],
  missingTool: ['未发现笔记搜索工具', '请确认 Locknote 提供只读的 search_notes 工具。', '检查配置', 'openSettings'],
  blocked: ['当前策略不允许搜索', '请检查智能体的 MCP 插件与工具访问策略。', '重新检查', 'getStatus'],
  gatewayUnavailable: ['本地网关未连接', '请等待 Desktop 恢复连接后重试。', '重新检查', 'getStatus'],
  timeout: ['Locknote 连接超时', '请确认服务正在运行。', '重新连接', 'reconnect'],
  unavailable: ['无法使用只读搜索', '请检查搜索工具的只读声明和当前智能体权限。', '重新检查', 'getStatus'],
  error: ['暂时无法访问 Locknote', '请稍后再试。', '重新检查', 'getStatus'],
};

export function activate({ views, mcp }) {
  return views.register({
    id: 'search', title: '笔记搜索', location: 'workspace',
    mount(container) {
      const doc = container.ownerDocument;
      function element(tag, text = '') {
        const node = doc.createElement(tag);
        node.textContent = text;
        return node;
      }
      const panel = element('section');
      const form = element('form');
      const input = element('input');
      input.type = 'search';
      input.placeholder = '搜索标题、正文或标签';
      input.setAttribute('aria-label', '笔记关键词');
      input.maxLength = 256;
      input.required = true;
      input.autocomplete = 'off';
      const search = element('button', '搜索');
      const notice = element('div');
      notice.setAttribute('role', 'status');
      const result = element('output');
      form.append(input, search);
      panel.append(element('h2', '搜索 Locknote 笔记'), element('p', '只读搜索 · 每次最多显示 10 条'), form, notice, result);
      container.replaceChildren(panel);
      let disposed = false;
      let busy = false;
      let status = 'checking';
      function display(next) {
        if (disposed) return;
        status = Object.prototype.hasOwnProperty.call(states, next) ? next : 'error';
        if (!['connected', 'checking', 'connecting', 'disconnected', 'timeout', 'gatewayUnavailable'].includes(status)) result.textContent = '';
        search.disabled = busy || status !== 'connected';
        notice.hidden = status === 'connected' && !!result.textContent;
        notice.className = result.textContent ? 'banner' : 'empty';
        const [title, description, label, action] = states[status];
        notice.replaceChildren(element('strong', title));
        if (description) notice.append(element('p', description));
        if (!action) return;
        const actions = element('div');
        if (action === 'reconnect' || status === 'unavailable') {
          const settings = element('button', '检查配置');
          settings.className = 'secondary';
          settings.onclick = () => update('openSettings');
          actions.append(settings);
        }
        const primary = element('button', label);
        primary.onclick = () => update(action);
        actions.append(primary);
        notice.append(actions);
      }
      async function update(action) {
        if (disposed || busy) return;
        busy = true;
        display(action === 'reconnect' ? 'connecting' : 'checking');
        let next;
        try { next = await mcp[action]('locknote'); }
        catch { next = 'error'; }
        busy = false;
        display(next);
      }
      form.onsubmit = async event => {
        event.preventDefault();
        const query = input.value.trim();
        if (disposed || !query || busy || status !== 'connected') return;
        busy = true;
        search.disabled = true;
        search.textContent = '搜索中…';
        try {
          const text = await mcp.call('locknote', 'search_notes', { query, limit: 10 });
          if (!disposed) result.textContent = text || '没有找到相关笔记。';
        } catch {
          if (disposed) return;
          try { status = await mcp.getStatus('locknote'); } catch { status = 'error'; }
          if (status === 'connected') status = 'error';
        } finally {
          busy = false;
          if (!disposed) {
            search.textContent = '搜索';
            display(status);
            input.focus();
          }
        }
      };
      input.focus();
      void update('getStatus');
      const subscription = mcp?.onStatusChange?.('locknote', next => { if (!busy) display(next); });
      return () => { disposed = true; subscription?.dispose(); panel.remove(); };
    },
  });
}
