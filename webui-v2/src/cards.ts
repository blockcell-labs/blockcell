import {cardBlocks, type ChartFocus} from '../../desktop/src/lib/chat-ui.ts'

export function cardRequest(question:string,project?:string,focus?:ChartFocus) {
  if (project || question.trimStart().startsWith('/')) return {}
  return {chat_ui:1,chat_ui_max:3,...(focus ? {chat_ui_focus:focus} : {})}
}

type Block = {type:string;lang?:string|null;meta?:string|null;value?:string;position?:{start:{offset?:number};end:{offset?:number}}}

export function readCards(text:string,nodes:Block[],parse=cardBlocks({deduplicate:true})) {
  const fences = []
  for (const node of nodes) {
    if (node.type !== 'code' || node.lang?.toLowerCase() !== 'blockcell-ui' || node.meta) continue
    const start = node.position?.start.offset, end = node.position?.end.offset
    if (start === undefined || end === undefined) continue
    const raw = text.slice(start,end)
    const marker = /^(`{3,}|~{3,})/.exec(raw)?.[1]
    if (!marker) continue
    const closing = raw.slice(raw.lastIndexOf('\n')+1).trim()
    const closed = closing.startsWith(marker) && !closing.replaceAll(marker[0],'')
    fences.push({start,closed,source:closed ? node.value : undefined})
  }
  const parsed = parse(fences.map(item => item.source))
  return new Map(fences.map(({start,closed},index) => [start,{closed,ordinal:index+1,card:parsed[index]}]))
}
