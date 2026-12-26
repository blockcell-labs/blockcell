export type WebReceipt = {id:string; chat:string; status:string}

export type RemoteApproval = {request_id:string;tool_name:string;description:unknown;paths?:string[]}
export type RemoteTurn = {
  id:string; seq:number; question:string; answer:string; stage:string; steps:string[]
  approvals:RemoteApproval[]; local_only?:boolean
}
export type ConversationEvent = {
  type:'conversation_changed'|'conversation_snapshot'|'conversation_result'
  agent_id:string; chat_id:string; reason?:string; run?:RemoteTurn|null; run_id?:string; ok?:boolean
}

export function observedTurn(previous:RemoteTurn|undefined, next:RemoteTurn|null|undefined) {
  if (!next) return undefined
  if (previous?.id === next.id && previous.seq > next.seq) return previous
  const stage = next.local_only ? '请在电脑端处理敏感授权' : next.approvals.length ? '等待授权' : next.stage || '正在处理'
  return {...next,stage}
}

export function activeReceipt(status?:string) {
  return status === 'accepted' || status === 'waiting'
}

export function terminalReceipt(receipt:WebReceipt, chat:string, ticket?:string) {
  return receipt.chat === chat && receipt.id === ticket &&
    ['completed','failed','cancelled','interrupted'].includes(receipt.status)
}

export function runLabel(status?:string) {
  switch (status) {
    case 'accepted': return '任务执行中'
    case 'waiting': return '等待授权'
    case 'failed': return '此轮回复未完成：任务执行失败'
    case 'interrupted': return '此轮回复未完成：服务已重启'
    case 'cancelled': return '任务已停止'
    default: return '此轮回复未完成'
  }
}

export function toolStage(tool:string, failed:boolean) {
  if (!failed) return '正在整理结果'
  return tool === 'camera_capture' ? '拍照失败，正在整理回复' : '工具调用失败，正在整理回复'
}
