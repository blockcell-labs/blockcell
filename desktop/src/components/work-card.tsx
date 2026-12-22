import { createContext, useContext } from 'react';
import type { KnowledgeSource } from '../lib/types';
import { store } from '../lib/store';
import { Icon } from './icons';

export const WorkSources = createContext<KnowledgeSource[] | undefined>(undefined);

export function useWorkSource() {
  const sources = useContext(WorkSources);
  return (path:string, line:number) => {
    const hit = sources?.find(source => source.path === path && source.line === line);
    if (!hit) return null;
    return <button className="chat-link" title={hit.path} onClick={() => {
      store.setFilter('knowledge',JSON.stringify(hit));
      store.setView('knowledge');
    }}><Icon name="i-book" />{hit.path.split('/').pop()} · 第 {hit.line} 行</button>;
  };
}
