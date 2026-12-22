export type WebReceipt = {id:string; chat:string; status:string}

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
