import { diagramSource } from './diagram';
import engine from 'mermaid/dist/mermaid.min.js?url';
import runner from './diagram-runner.js?url&no-inline';

let queue = Promise.resolve();

function image(svg: unknown) {
  if (typeof svg !== 'string' || svg.length > 8000000) throw Error('无法解析图表，请检查语法');
  const doc = new DOMParser().parseFromString(svg, 'image/svg+xml');
  const root = doc.documentElement;
  if (root.localName !== 'svg' || doc.querySelector('parsererror')) throw Error('图表格式无效');
  root.querySelectorAll('script,foreignObject,image,iframe,object,embed,animate,animateMotion,animateTransform,set').forEach(node => node.remove());
  for (const element of [root, ...root.querySelectorAll('*')]) {
    for (const attr of [...element.attributes]) {
      if (/^on/i.test(attr.localName) || (attr.localName === 'href' && !attr.value.startsWith('#'))) element.removeAttributeNode(attr);
    }
  }
  const result = new XMLSerializer().serializeToString(root);
  if (/@import|url\(\s*['"]?[^#\s'"]/i.test(result)) throw Error('图表包含外部资源');
  return new Blob([result], {type:'image/svg+xml;charset=utf-8'});
}

async function render(language:string, text:string, dark:boolean, signal:AbortSignal, direction?:string) {
  signal.throwIfAborted();
  const source = diagramSource(language,text,direction);
  const nonce = crypto.randomUUID();
  const frame = document.createElement('iframe');
  frame.setAttribute('sandbox','allow-scripts');
  frame.setAttribute('aria-hidden','true');
  frame.tabIndex = -1;
  frame.style.cssText = 'position:fixed;left:-10000px;top:0;width:1200px;height:800px;visibility:hidden;pointer-events:none';
  const channel = new MessageChannel();
  let timeout: number | undefined;
  let cancel = () => {};
  try {
    const result = await new Promise<unknown>((resolve,reject) => {
      timeout = window.setTimeout(() => reject(Error('图表渲染超时')), 12000);
      channel.port1.onmessage = event => resolve(event.data);
      cancel = () => reject(signal.reason);
      signal.addEventListener('abort',cancel,{once:true});
      frame.onload = () => frame.contentWindow?.postMessage({source,theme:dark ? 'dark' : 'default'},'*',[channel.port2]);
      frame.srcdoc = `<meta http-equiv="Content-Security-Policy" content="default-src 'none'; script-src 'nonce-${nonce}'; style-src 'unsafe-inline'">` +
        [engine,runner].map(path => `<script nonce="${nonce}" src="${new URL(path,document.baseURI).href}"></script>`).join('');
      document.body.append(frame);
    });
    return image(result);
  } finally {
    clearTimeout(timeout);
    signal.removeEventListener('abort',cancel);
    channel.port1.close();
    frame.remove();
  }
}

export function renderDiagram(language:string, text:string, dark:boolean, signal:AbortSignal, direction?:string) {
  const result = queue.then(() => render(language,text,dark,signal,direction));
  queue = result.then(() => undefined, () => undefined);
  return result;
}
