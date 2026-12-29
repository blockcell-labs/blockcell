export type WebReceipt = {id:string; chat:string; status:string}

const memberStatus = {running:'执行中', reported:'已汇报', failed:'执行失败', no_confirmed_edits:'未确认改动'}
type CodingMember = {
  name:string; status:keyof typeof memberStatus; round:number; tokens:number; tools:number; files:number
}
export type CodingTeam = {stage:'working'|'reviewing'|'incomplete'; members:CodingMember[]}

export function decodeCodingTeam(value:unknown):CodingTeam|undefined {
  if (!value || typeof value !== 'object') return
  const {stage,members} = value as CodingTeam
  if (stage !== 'working' && stage !== 'reviewing' && stage !== 'incomplete') return
  if (!Array.isArray(members) || !members.length || members.length > 4) return
  const clean:CodingMember[] = []
  for (const member of members) {
    if (!member || typeof member !== 'object') return
    const {name,status,round,tokens,tools,files} = member
    if (typeof name !== 'string' || !/^[a-zA-Z0-9_-]{1,48}$/.test(name) || clean.some(item => item.name === name)) return
    if (typeof status !== 'string' || !Object.hasOwn(memberStatus,status)) return
    if (round < 1 || ![round,tokens,tools,files].every(count => Number.isSafeInteger(count) && count >= 0)) return
    clean.push({name,status,round,tokens,tools,files})
  }
  return {stage,members:clean}
}

export function teamSummary(team:CodingTeam) {
  const running = team.members.filter(member => member.status === 'running').length
  const stage = team.stage === 'incomplete' ? '协作未完成' : team.stage === 'reviewing' ? '已交主 Agent 复核' : `${running} 人执行中`
  return `编程团队 · ${team.members.length} 人 · ${stage}`
}

export function memberSummary(member:CodingMember) {
  return `${member.name} · 第 ${member.round} 轮 · ${memberStatus[member.status]} · ${member.tokens.toLocaleString()} Token · ${member.tools} 次工具调用 · ${member.files} 个文件改动`
}

export type RemoteApproval = {request_id:string;tool_name:string;description:unknown;paths?:string[]}
export type RemoteTurn = {
  coding_team?:CodingTeam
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
  return {...next,stage,coding_team:decodeCodingTeam(next.coding_team)}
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
