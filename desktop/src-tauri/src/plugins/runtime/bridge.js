(() => {
  const {port1, port2} = new MessageChannel();
  const pending = new Map();
  let sequence = 0;
  port1.onmessage = ({data}) => {
    if (data.command) {
      void window.runPluginCommand(data.command).catch(() => {});
      return;
    }
    const request = pending.get(data.id);
    if (!request) return;
    pending.delete(data.id);
    if (data.error) request.reject(Error(data.error));
    else request.resolve(data.reply);
  };
  parent.postMessage('blockcell:init', '*', [port2]);
  const endpoint = channel => Object.freeze({
    postMessage(body) {
      if (pending.size >= 32) return Promise.reject(Error('插件请求过多'));
      const id = ++sequence;
      return new Promise((resolve, reject) => {
        pending.set(id, {resolve, reject});
        port1.postMessage({id, channel, body});
      });
    },
  });
  return Object.freeze({
    blockcellLifecycle: endpoint('lifecycle'),
    blockcellStorage: __STORAGE__ ? endpoint('storage') : undefined,
    blockcellSearch: __SEARCH__ ? endpoint('search') : undefined,
  });
})()
