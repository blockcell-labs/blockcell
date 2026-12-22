import {createContext, lazy, memo, Suspense, useContext, useEffect, useMemo, useRef, useState} from 'react'
import {readCards} from './cards'
import {cardBlocks, type ChartFocus} from '../../desktop/src/lib/chat-ui'
import Markdown, {type Components} from 'react-markdown'
import remarkGfm from 'remark-gfm'
import {Check, Copy, Wrench} from 'lucide-react'

const Highlight = lazy(() => import('./Highlight').catch(() => ({default:({text}:{text:string}) => text})))
const CardView = lazy(() => import('./CardView').catch(() => ({default:({source}:{source:string}) => <details><summary>卡片加载失败，查看数据</summary><pre>{source}</pre></details>})))
export const CardActions = createContext<{append:(text:string)=>void;focus:(value?:ChartFocus)=>void} | null>(null)

export function CopyButton({text,label}:{text:string;label:string}) {
  const [status,setStatus] = useState('')
  const timer = useRef<number>()
  useEffect(() => () => clearTimeout(timer.current),[])
  async function copy() {
    try { await navigator.clipboard.writeText(text); setStatus('已复制') }
    catch { setStatus('请手动选择复制') }
    clearTimeout(timer.current)
    timer.current = window.setTimeout(() => setStatus(''),2400)
  }
  return <button className="copyAction" title={label} aria-label={label} onClick={copy}>
    {status === '已复制' ? <Check className="good"/> : <Copy/>}<span aria-live="polite">{status || label}</span>
  </button>
}

export function Steps({steps}:{steps:string[]}) {
  if (!steps.length) return null
  return <details className="toolSteps"><summary>执行过程 · {steps.length} 步</summary>
    <ol>{steps.map((step,index) => <li key={index} className="row"><Wrench/>{step}</li>)}</ol>
  </details>
}

type ReplyState = {streaming:boolean;latest:boolean;cards?:ReturnType<typeof readCards>}
const ReplyContext = createContext<ReplyState>({streaming:false,latest:false})

const CodeBlock:Components['pre'] = ({node,children}) => {
  const {cards,streaming,latest} = useContext(ReplyContext)
  const pending = <div className="chat-card-pending muted" role="status">正在整理数据…</div>
  const code = node?.children[0]
  const entry = cards?.get(node?.position?.start.offset ?? -1)
  if (entry) {
    if (entry.card === false) return null
    if (streaming && !entry.closed) return pending
    const source = code?.type === 'element' && code.children[0]?.type === 'text' ? code.children[0].value : ''
    if (!entry.card) return <details className="chat-card-invalid"><summary>卡片格式不完整，查看原文</summary><pre>{source}</pre></details>
    return <Suspense fallback={pending}><CardView key={source} card={entry.card} source={source} ordinal={entry.ordinal} latest={latest} streaming={streaming}/></Suspense>
  }
  if (code?.type !== 'element' || code.tagName !== 'code' || code.children[0]?.type !== 'text') return <pre>{children}</pre>
  const source = code.children[0].value.replace(/\n$/,'')
  const language = /\blanguage-([\w+-]+)/.exec(String(code.properties.className))?.[1].toLowerCase() || ''
  return <div className="codeBlock">
    <div className="row"><span className="grow cut">{language || '文本'}</span>{!streaming && <CopyButton text={source} label="复制代码"/>}</div>
    <pre><code>{streaming || !language || source.length > 24000 ? source :
      <Suspense fallback={source}><Highlight text={source} language={language}/></Suspense>}</code></pre>
  </div>
}

export const Reply = memo(function Reply({text,streaming = false,latest = false}: {text:string;streaming?:boolean;latest?:boolean}) {
  const parse = useMemo(() => cardBlocks({deduplicate:true}),[])
  const state:ReplyState = {streaming,latest}
  return <ReplyContext.Provider value={state}>
    <Markdown remarkPlugins={[remarkGfm,() => tree => {
      if (/blockcell-ui/i.test(text)) state.cards = readCards(text,tree.children,parse)
    }]} components={{
      img: ({alt}) => <span className="muted">[图片：{alt || '未加载远程资源'}]</span>,
      a: ({href, children}) => href && /^https?:\/\//i.test(href) ? <a href={href} target="_blank" rel="noreferrer">{children}</a> : <span>{children}</span>,
      pre: CodeBlock,
    }}>{text}</Markdown>
  </ReplyContext.Provider>
})
