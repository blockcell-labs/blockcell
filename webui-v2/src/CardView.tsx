import {useContext,useState} from 'react'
import {CardBody,type CardState,type SelectorProps} from '../../desktop/chat-ui/body'
import {cardText,type ChatCard} from '../../desktop/src/lib/chat-ui'
import {CardActions,CopyButton} from './Reply'
import './cards.css'

function Options({label,value,items,choose}:SelectorProps) {
  return <div className="cardOptions" role="group" aria-label={label}>
    {items.map(item => <button key={item.value} aria-pressed={item.value === value} onClick={() => choose(item.value)}>{item.label}</button>)}
  </div>
}

export default function CardView({card,ordinal,latest,streaming}:{card:ChatCard;ordinal:number;latest:boolean;streaming:boolean;source:string}) {
  const actions = useContext(CardActions)
  const [state,setState] = useState<CardState>({})
  function update(patch:CardState) {
    const next = {...state,...patch}
    setState(next)
    if (latest && !streaming) actions?.focus(card.type === 'chart' || card.type === 'dashboard'
      ? {card:ordinal,series:(next.index ?? 0)+1,style:next.style ?? card.style ?? 'area'} : undefined)
  }
  return <section className="chat-card" aria-label={card.title}>
    <div className="chat-card-head"><strong>{card.title}</strong>
      <CopyButton text={cardText(card,state.checked)} label="复制卡片数据"/>
    </div>
    <CardBody card={card} state={state} update={update} Dropdown={Options} append={streaming ? undefined : actions?.append}/>
  </section>
}
