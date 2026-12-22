export function installSdk(context, permissions, send) {
  const has = name => permissions.includes(name);
  const scoped = prefix => permissions.some(name => name.startsWith(prefix));
  async function invoke(method, args = {}) {
    return JSON.parse(await send({op:'sdk', method, args}));
  }
  if (has('llm.chat') || scoped('http.request:') || scoped('mcp.call:')) context.permissions = Object.freeze({
    has: capability => invoke('permissions.has', {capability}),
    request: capability => invoke('permissions.request', {capability}),
  });
  async function run(method, args, onDelta) {
    const {signal, ...input} = args;
    signal?.throwIfAborted();
    const result = await invoke(method, input);
    if (!result?.job) return result;
    const job = result.job;
    try {
      for (;;) {
        signal?.throwIfAborted();
        const reply = await invoke('job.poll', {job});
        if (reply.done) return reply.value;
        if (reply.delta) onDelta?.(reply.delta);
        else await new Promise(resolve => setTimeout(resolve, 40));
      }
    } finally { await invoke('job.cancel', {job}).catch(() => {}); }
  }
  if (has('fs.private')) context.fs = Object.freeze({
    readText: path => invoke('fs.readText',{path}), writeText: (path,text) => invoke('fs.writeText',{path,text}),
    list: (path = '') => invoke('fs.list',{path}), delete: path => invoke('fs.delete',{path}),
  });
  if (has('db.sqlite')) context.db = Object.freeze({open: name => Object.freeze({
    query: (sql, params = []) => invoke('db.query',{name,sql,params}),
    execute: (sql, params = []) => invoke('db.execute',{name,sql,params}),
    transaction: statements => invoke('db.transaction',{name,statements}),
  })});
  if (scoped('http.request:')) {
    context.http = Object.freeze({
      get: (url, options = {}) => run('http.get',{...options,url}),
      post: (url, options = {}) => run('http.post',{...options,url}),
      download: (url, options = {}) => run('http.download',{...options,url}),
    });
    context.secrets = Object.freeze({has: domain => invoke('secrets.has',{domain}), configure: domain => invoke('secrets.configure',{domain})});
  }
  if (has('llm.chat')) context.llm = Object.freeze({
    complete: options => run('llm.complete',options), chat: options => run('llm.chat',options),
    stream: (options,onDelta) => run('llm.stream',options,onDelta),
    getStatus: () => run('llm.status',{}), listModels: () => run('llm.models',{}),
  });
  if (has('dialog.file') || has('dialog.confirm')) context.dialog = Object.freeze({
    confirm: message => invoke('dialog.confirm',{message}), openFile: () => invoke('dialog.openFile'),
    saveFile: text => invoke('dialog.saveFile',{text}),
  });
  if (scoped('clipboard.')) context.clipboard = Object.freeze({
    readText: () => invoke('clipboard.read'), writeText: text => invoke('clipboard.write',{text}),
  });
  if (scoped('mcp.call:')) {
    const legacy = context.mcp;
    const manage = async (server, action, tool) => {
      if (server === 'locknote' && legacy) return legacy[action](server);
      await invoke(`mcp.${action}`, {server, tool});
      return run('mcp.status', {server});
    };
    context.mcp = Object.freeze({...legacy,
      requestAccess: (server, tool) => manage(server, 'requestAccess', tool),
      reconnect: server => manage(server, 'reconnect'),
      openSettings: server => manage(server, 'openSettings'),
      getStatus: server => server === 'locknote' && legacy ? legacy.getStatus(server) : run('mcp.status',{server}),
      listTools: async server => server === 'locknote' && legacy ? (await legacy.getStatus(server) === 'connected' ? ['search_notes'] : []) : run('mcp.list',{server}),
      call: (server,tool,args) => server === 'locknote' && legacy ? legacy.call(server,tool,args) : run('mcp.call',{server,tool,args}),
    });
  }
}
