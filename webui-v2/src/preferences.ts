export type Model = {provider:string; model:string}
export type Agent = {id:string; name?:string; enabled?:boolean}
export type Health = {version?:string; conversation_watch?:number; web_runs?:number; web_projects?:number; web_workbench?:number; web_activity?:number; web_push?:number}

export function agentOptions(list:Agent[]) {
  const agents = new Map([['default','默认助手']])
  for (const item of list) {
    if (!item.id || item.enabled === false || (agents.has(item.id) && item.id !== 'default')) continue
    agents.set(item.id,item.name?.trim() || agents.get(item.id) || item.id)
  }
  return Array.from(agents,([id,name]) => ({id,name}))
}

export function sameModel(first?:Model|null,second?:Model|null) {
  return first?.provider === second?.provider && first?.model === second?.model
}

export function modelOptions(list:Model[]) {
  const models:Model[] = []
  for (const item of list) {
    if (item.provider?.trim() && item.model?.trim() && !models.some(model => sameModel(model,item))) models.push(item)
  }
  return models
}

export function storedModel(value:string|null):Model|null|undefined {
  if (value === null) return undefined
  try {
    const saved = JSON.parse(value)
    if (saved === null) return null
    if (typeof saved.provider === 'string' && typeof saved.model === 'string') return {provider:saved.provider,model:saved.model}
  } catch { return undefined }
}

export function resolveModel(models:Model[], preferred?:Model|null, override?:Model|null) {
  const selected = override === undefined ? preferred : override
  const model = models.find(item => sameModel(item,selected))
  return {model,missing:!!selected && !model}
}

export function canSend(event:Pick<KeyboardEvent,'key'|'isComposing'|'ctrlKey'|'metaKey'|'shiftKey'|'altKey'>, modifier:boolean, touch:boolean) {
  return event.key === 'Enter' && !event.isComposing && !event.shiftKey && !event.altKey &&
    (event.ctrlKey || event.metaKey || (!modifier && !touch))
}

export function connectionType(address:string) {
  const {hostname,protocol} = new URL(address)
  if (protocol === 'https:') return 'encrypted'
  return hostname === 'localhost' || hostname === '[::1]' || /^127\.\d+\.\d+\.\d+$/.test(hostname) ? 'local' : 'plain'
}
