export function association(chat: string, agent: string, recentId?: string | null) {
  if (!chat || chat === 'new') return;
  const key = `project:${JSON.stringify([agent, chat])}`;
  try {
    if (recentId === null) window.localStorage.removeItem(key);
    else if (recentId) window.localStorage.setItem(key, recentId);
    return window.localStorage.getItem(key);
  } catch { return; }
}

export function lastProjectChat(agent: string, project: string, chat?: string) {
  const key = `project-last:${JSON.stringify([agent, project])}`;
  try {
    if (chat && chat !== 'new') window.localStorage.setItem(key, chat);
    return window.localStorage.getItem(key);
  } catch { return; }
}
