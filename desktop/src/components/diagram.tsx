import { useEffect, useRef, useState, useSyncExternalStore } from 'react';
import { store } from '../lib/store';
import { renderDiagram } from '../lib/diagram-renderer';
import { CopyButton } from './CopyButton';
import './diagram.css';

const theme = () => store.getSnapshot().theme;

export function Diagram({language,text,passive,direction}: {language:string; text:string; passive:boolean; direction?:string}) {
  const dark = useSyncExternalStore(store.subscribe, theme) === 'dark';
  const host = useRef<HTMLElement>(null);
  const modal = useRef<HTMLDialogElement>(null);
  const [visible, reveal] = useState(false);
  const [source, toggle] = useState(false);
  const [zoom, scale] = useState(100);
  const [url, display] = useState('');
  const [error, fail] = useState('');
  const [full, maximize] = useState(false);
  useEffect(() => {
    const observer = new IntersectionObserver(entries => {
      if (entries.some(entry => entry.isIntersecting)) { reveal(true); observer.disconnect(); }
    }, {rootMargin:'240px'});
    observer.observe(host.current!);
    return () => observer.disconnect();
  }, []);
  useEffect(() => {
    if (!visible) return;
    const controller = new AbortController();
    let objectURL = '';
    display(''); fail('');
    renderDiagram(language,text,dark,controller.signal,direction).then(blob => {
      if (!controller.signal.aborted) { objectURL = URL.createObjectURL(blob); display(objectURL); }
    }).catch(reason => {
      if (!controller.signal.aborted) fail(reason instanceof Error ? reason.message : '图表渲染失败');
    });
    return () => { controller.abort(); if (objectURL) URL.revokeObjectURL(objectURL); };
  }, [visible,language,text,dark,direction]);
  const code = !!error || source;
  const content = <>
    <div className="diagram-bar">
      <strong>{language === 'flowchart' ? '流程图' : 'Mermaid'}</strong>
      {!passive && <>
        <button aria-pressed={!code} disabled={!!error} onClick={() => toggle(false)}>图表</button>
        <button aria-pressed={code} onClick={() => toggle(true)}>源码</button>
        <CopyButton text={text} label="复制图表源码" />
        {url && <a href={url} download="diagram.svg" aria-label="导出 SVG" data-tip="导出 SVG">SVG ↓</a>}
        <button aria-label={full ? '退出全屏' : '全屏查看'} data-tip={full ? '退出全屏' : '全屏查看'} onClick={() => {
          if (full) modal.current?.close();
          else { maximize(true); modal.current?.showModal(); }
        }}>{full ? '关闭' : '⛶'}</button>
      </>}
    </div>
    {error && <div role="status" className="diagram-error">{error}，已显示源码</div>}
    {code ? <pre className="code md-pre"><code>{text}</code></pre> : !url ? <div className="diagram-loading">正在绘制图表…</div> : <>
      <div className="diagram-canvas"><img src={url} alt="Markdown 图表" style={{width:`${zoom}%`}} /></div>
      {!passive && <div className="diagram-zoom">
        <button aria-label="缩小图表" disabled={zoom <= 25} onClick={() => scale(zoom-25)}>−</button>
        <button aria-label="重置缩放" onClick={() => scale(100)}>{zoom}%</button>
        <button aria-label="放大图表" disabled={zoom >= 400} onClick={() => scale(zoom+25)}>＋</button>
      </div>}
    </>}
  </>;
  return <section ref={host} className="diagram">
    {!full && content}
    <dialog aria-label="图表预览" ref={modal} onClose={() => maximize(false)} onKeyDown={event => event.stopPropagation()}>{full && content}</dialog>
  </section>;
}
