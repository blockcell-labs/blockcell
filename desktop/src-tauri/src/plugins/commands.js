export function commandRegistry(ids) {
  const handlers = new Map();
  let busy = false;
  let disposed = false;
  return {
    register(id, handler) {
      if (disposed || !ids.includes(id) || handlers.has(id) || typeof handler !== 'function') throw Error('Invalid plugin command');
      const registration = { handler };
      handlers.set(id, registration);
      return { dispose() { if (handlers.get(id) === registration) handlers.delete(id); } };
    },
    async run(id) {
      const registration = handlers.get(id);
      if (disposed || busy || !registration) throw Error('Plugin command unavailable');
      busy = true;
      try { await registration.handler(); } finally { busy = false; }
    },
    dispose() {
      disposed = true;
      handlers.clear();
    },
  };
}
