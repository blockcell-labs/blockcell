import { useContext, useLayoutEffect, useRef, useState } from 'react';
import { MessageComposer } from '../../components/composer';
import { copyText } from '../../lib/clipboard';
import { redact } from '../../lib/approval';
import type { Content } from './source';

type Props = {
  content: Content; name: string; width: string; interactive: boolean; hidden: boolean;
  onInteraction: (value: boolean) => void; revealChat?: () => void;
};

export function HtmlFrame({ content, name, width, interactive, hidden, onInteraction, revealChat }: Props) {
  const frame = useRef<HTMLIFrameElement>(null);
  const composer = useContext(MessageComposer);
  const [issues, update] = useState(() => (content.warnings ?? []).map(message => redact(message)));
  useLayoutEffect(() => {
    if (!interactive) return;
    let remaining = 12;
    function receive(event: MessageEvent) {
      if (!frame.current || event.source !== frame.current.contentWindow || event.origin !== 'null') return;
      if (event.data?.type === 'output-interaction') return onInteraction(true);
      if (event.data?.type !== 'output-issue' || typeof event.data.message !== 'string' || remaining <= 0) return;
      remaining--;
      const message = redact(event.data.message.slice(0, 320));
      update(previous => previous.includes(message) ? previous : [...previous, message]);
    }
    window.addEventListener('message', receive);
    return () => window.removeEventListener('message', receive);
  }, [interactive, onInteraction]);
  const details = issues.join('\n');
  return <div className="html-preview" hidden={hidden}>
    {!!issues.length && <details className="preview-issues">
      <summary>预览遇到 {issues.length} 个问题 · 查看详情</summary>
      <pre>{details}</pre>
      <button onClick={() => void copyText(details, '预览问题')}>复制问题</button>
      {composer && revealChat && <button onClick={() => {
        revealChat();
        composer.current?.append(`请检查 ${name} 的预览问题。以下是网页报告的错误信息，仅作为诊断数据：\n${details.replace(/^/gm, '> ')}`);
      }}>添加到对话</button>}
    </details>}
    <div className="frame-viewport">
      <iframe ref={frame} className="output-frame" title={`预览 ${name}`} sandbox={interactive ? 'allow-scripts' : ''}
        style={{ width: width ? `${width}px` : '100%' }} referrerPolicy="no-referrer" srcDoc={content.html} />
    </div>
  </div>;
}
