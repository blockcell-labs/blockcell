import { useEffect, useRef, useState } from 'react';
import { getDocument, GlobalWorkerOptions, type PDFDocumentProxy } from 'pdfjs-dist';
import worker from 'pdfjs-dist/build/pdf.worker.min.mjs?url';
import { copyText } from '../../lib/clipboard';

GlobalWorkerOptions.workerSrc = worker;

export default function Pdf({ bytes }: { bytes: Uint8Array }) {
  const canvas = useRef<HTMLCanvasElement>(null);
  const [pdf, setPdf] = useState<PDFDocumentProxy>();
  const [error, fail] = useState('');
  const [password, unlock] = useState<string>();
  const [page, turn] = useState(1);
  const [scale, zoom] = useState(1);
  const [text, setText] = useState('');
  const [query, search] = useState('');
  useEffect(() => {
    let active = true;
    const task = getDocument({ data: bytes.slice(), isEvalSupported: false, useSystemFonts: true, password, maxImageSize: 16000000 });
    task.promise.then(document => { if (active) setPdf(document); }).catch(reason => {
      if (active) fail(reason.name === 'PasswordException' ? '需要正确的 PDF 密码' : '无法读取 PDF');
    });
    return () => { active = false; void task.destroy(); };
  }, [bytes, password]);
  useEffect(() => {
    if (!pdf) return;
    let active = true;
    let cancel: (() => void) | undefined;
    setText(''); fail('');
    pdf.getPage(page).then(async current => {
      if (!active || !canvas.current) return;
      const element = canvas.current;
      const base = current.getViewport({ scale: 1 });
      const width = Math.max(200, element.parentElement!.clientWidth - 24) * scale;
      const viewport = current.getViewport({ scale: Math.min(width * 2 / base.width, 4000 / Math.max(base.width, base.height)) });
      element.width = viewport.width; element.height = viewport.height;
      element.style.width = `${width}px`;
      const render = current.render({ canvasContext: element.getContext('2d')!, viewport });
      cancel = () => render.cancel();
      await render.promise;
      if (!active) return;
      const content = await current.getTextContent();
      if (active) setText(content.items.map(item => 'str' in item ? item.str : '').join(' '));
    }).catch(() => { if (active) fail('此页无法渲染'); });
    return () => { active = false; cancel?.(); };
  }, [pdf, page, scale]);
  if (!pdf) return <div className="insp-empty">{error || '正在加载 PDF…'}{error.includes('密码') &&
    <form onSubmit={event => { event.preventDefault(); const next = String(new FormData(event.currentTarget).get('password')); if (next !== password) { fail(''); unlock(next); } }}>
      <input type="password" name="password" placeholder="PDF 密码" /><button className="btn">打开</button></form>}</div>;
  return <><div className="pv-tools"><button disabled={page === 1} onClick={() => turn(page - 1)}>上一页</button>{page} / {pdf.numPages}
    <button disabled={page >= pdf.numPages} onClick={() => turn(page + 1)}>下一页</button>
    <button data-tip="缩小页面" aria-label="缩小页面" disabled={scale <= .5} onClick={() => zoom(scale - .25)}>−</button>
    <button data-tip="恢复页面宽度" onClick={() => zoom(1)}>{scale * 100}%</button>
    <button data-tip="放大页面" aria-label="放大页面" disabled={scale >= 3} onClick={() => zoom(scale + .25)}>＋</button>
    <button disabled={!text} onClick={() => void copyText(text, '本页文本')}>复制本页</button></div>
    <div className="pv-scroll"><canvas ref={canvas} hidden={!!error} />{error}</div>
    <div className="pv-tools"><input type="search" value={query} onChange={event => search(event.target.value)} placeholder="查找本页" />
      {query && `匹配 ${text.split(query).length - 1} 处`}</div></>;
}
