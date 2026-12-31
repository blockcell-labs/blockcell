import { useContext, useState } from 'react';
import { Popup, selectedText, type Point } from './context-menu';
import { copyText } from '../lib/clipboard';
import { MessageComposer } from './composer';

export function usePreviewSelection() {
  const composer = useContext(MessageComposer);
  const [menu, show] = useState<{point:Point; text:string}>();
  function onContextMenu(event: React.MouseEvent<HTMLElement>) {
    const selection = document.getSelection();
    if (!selection?.rangeCount || selection.isCollapsed || !event.currentTarget.contains(selection.getRangeAt(0).commonAncestorContainer)) return;
    const text = selectedText(event.target as Element);
    if (!text) return;
    event.preventDefault();
    event.stopPropagation();
    show({point:{x:event.clientX,y:event.clientY},text});
  }
  return {onContextMenu, popup: menu && <Popup point={menu.point} close={() => show(undefined)} items={[
    ['复制', () => void copyText(menu.text,'选中文字')],
    !!composer && ['引用到对话', () => composer.current?.quote(menu.text)],
  ]} />};
}
