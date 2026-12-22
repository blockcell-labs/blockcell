export type Output = {path:string; text?:string}
export const previewLimit = 512 * 1024
export const isHtml = (path:string) => /\.html?$/i.test(path)

const extensions = new Map(Object.entries({
  html:'html',htm:'html',css:'css',js:'js',javascript:'js',ts:'ts',typescript:'ts',tsx:'tsx',jsx:'jsx',
  json:'json',python:'py',py:'py',sql:'sql',go:'go',rust:'rs',java:'java',cpp:'cpp',c:'c',yaml:'yaml',
  xml:'xml',markdown:'md',md:'md',csv:'csv',bash:'sh',sh:'sh',shell:'sh',
}))

export function collectOutputs(messages:{role:string;content:string;media?:string[]|null}[]) {
  const seen = new Set<string>()
  const outputs:Output[] = []
  let count = 0
  for (const message of [...messages].reverse()) {
    if (message.role !== 'assistant') continue
    for (const path of message.media || []) {
      if (!path || seen.has(path)) continue
      seen.add(path)
      outputs.push({path})
    }
    let fence: {marker:string; extension?:string; start:number} | undefined
    for (const match of message.content.matchAll(/^ {0,3}(`{3,}|~{3,})([^\r\n]*)(?:\r?\n|$)/gm)) {
      const [,marker,info] = match
      if (!fence) {
        const extension = extensions.get(info.trim().split(/\s+/)[0].toLowerCase())
        fence = {marker,extension,start:match.index! + match[0].length}
      } else if (marker.startsWith(fence.marker) && !info.trim()) {
        const text = message.content.slice(fence.start,match.index)
        if (fence.extension && text.trim()) outputs.push({path:`代码片段-${++count}.${fence.extension}`,text})
        fence = undefined
      }
    }
  }
  return outputs
}

export function decodeText(bytes:Uint8Array) {
  if (bytes.length > previewLimit || bytes.includes(0)) throw new Error('无法预览')
  return new TextDecoder('utf-8',{fatal:true}).decode(bytes)
}
