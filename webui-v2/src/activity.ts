export const statusLabel = {accepted:'执行中', waiting:'等待授权', completed:'已完成', failed:'执行失败', interrupted:'已中断', cancelled:'已停止'}
export type Receipt = {id:string; chat:string; created:number; status:keyof typeof statusLabel}
export type Watch = {started:number; project?:string; attached:boolean; digest:string; read?:boolean; push?:boolean}

export function taskAlert(previous:Receipt['status']|undefined, status:Receipt['status'], hidden:boolean) {
  if (!hidden || previous === status || (previous !== 'accepted' && previous !== 'waiting')) return
  if (status === 'waiting' || status === 'completed' || status === 'failed' || status === 'interrupted') return '任务' + statusLabel[status]
}

export function groupActivity(remote:Receipt[], live:Receipt[]) {
  const rows = new Map(remote.map(item => [item.id,item]))
  for (const item of live) {
    const saved = rows.get(item.id)
    if (!saved || saved.status === 'accepted' || saved.status === 'waiting') rows.set(item.id,item)
  }
  const sorted = [...rows.values()].sort((first,second) => second.created-first.created)
  return {
    waiting: sorted.filter(item => item.status === 'waiting'),
    running: sorted.filter(item => item.status === 'accepted'),
    ended: sorted.filter(item => item.status !== 'waiting' && item.status !== 'accepted'),
  }
}

export async function fingerprint(id:string, text:string) {
  if (!crypto.subtle) return ''
  const bytes = await crypto.subtle.digest('SHA-256',new TextEncoder().encode(id + ':' + text))
  return Array.from(new Uint8Array(bytes), byte => byte.toString(16).padStart(2,'0')).join('')
}

export async function retryText(id:string, digest:string, candidates:string[]) {
  if (!digest) return
  for (const text of candidates) {
    if (await fingerprint(id,text) === digest) return text
  }
}
