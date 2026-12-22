import type {ReactNode} from 'react'
import Prism, {type Token} from 'prismjs'
import 'prismjs/components/prism-typescript'
import 'prismjs/components/prism-json'
import 'prismjs/components/prism-python'
import 'prismjs/components/prism-bash'
import 'prismjs/components/prism-sql'
import 'prismjs/components/prism-rust'
import 'prismjs/components/prism-go'

Prism.manual = true

function render(tokens:Token | Token[]):ReactNode {
  if (typeof tokens === 'string') return tokens
  if (Array.isArray(tokens)) return tokens.map((token,index) => typeof token === 'string' ? token :
    <span key={index} className={'token ' + token.type}>{render(token.content)}</span>)
  return render([tokens])
}

export default function Highlight({text,language}:{text:string;language:string}) {
  const grammar = Prism.languages[language]
  if (!Object.hasOwn(Prism.languages,language) || !grammar || typeof grammar !== 'object') return text
  try { return render(Prism.tokenize(text,grammar)) }
  catch { return text }
}
