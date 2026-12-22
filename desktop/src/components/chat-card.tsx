import { createContext, memo, useContext, useMemo, useState } from 'react';
import { CardBody, type CardState } from '../../chat-ui/body';
import { cardText, pluginDraft, type ChatCard } from '../lib/chat-ui';
import { store } from '../lib/store';
import { supportsPackages } from '../plugins/packages';
import { MessageComposer } from './composer';
import { CopyButton } from './CopyButton';
import { Dropdown } from './Dropdown';
import { ActionMenu } from './page-actions';
import { useWorkSource } from './work-card';

export type { CardState };
export const CardMemory = createContext<Map<string,CardState> | null>(null);

export const ChatCardView = memo(function ChatCardView({card, allowPlugin, cacheKey, messageId, ordinal}: {
  card: ChatCard; allowPlugin: boolean; cacheKey:string; messageId?:string; ordinal:number;
}) {
  const composer = useContext(MessageComposer);
  const memory = useContext(CardMemory);
  const [state, setState] = useState<CardState>(() => memory?.get(cacheKey) ?? {});
  const {index = 0} = state;
  const source = useWorkSource();
  const copy = useMemo(() => cardText(card,state.checked), [card,state.checked]);
  function update(patch: CardState) {
    const next = {...state,...patch};
    if (messageId && allowPlugin) {
      store.focusChart(messageId, card.type === 'chart' || card.type === 'dashboard'
        ? {card:ordinal,series:(next.index ?? 0) + 1,style:next.style ?? card.style ?? 'area'} : undefined);
    }
    setState(next);
    if (!memory) return;
    memory.delete(cacheKey);
    memory.set(cacheKey,next);
    if (memory.size > 64) memory.delete(memory.keys().next().value!);
  }
  return <section className="chat-card" aria-label={card.title}>
    <div className="chat-card-head"><strong>{card.title}</strong><div className="chat-card-tools">
      <CopyButton text={copy} label="复制卡片数据" />
      {allowPlugin && composer && supportsPackages() && <ActionMenu label="卡片更多操作">
        <button role="menuitem" onClick={() => composer.current?.fromCard(pluginDraft(card,index,state.style))}>制作成插件</button>
      </ActionMenu>}
    </div></div>
    <CardBody card={card} state={state} update={update} Dropdown={Dropdown} source={source}
      append={composer ? text => composer.current?.append(text) : undefined} />
  </section>;
});
