import { API } from './api';
import { artifactPath, type Artifact } from './artifacts';

type Content = Awaited<ReturnType<typeof API.fileContent>>;

function imageUrl(file: Content) {
  if (!/^image\/(png|jpeg|gif|webp|bmp|svg\+xml)$/.test(file.mime_type)) throw new Error('暂不支持这种图片格式');
  return `data:${file.mime_type};${file.encoding === 'base64' ? 'base64,' + file.content : 'charset=utf-8,' + encodeURIComponent(file.content)}`;
}

const bootstrap = `(()=>{const page=JSON.parse(document.currentScript.dataset.page);document.write(page.html.replace(/__BC_SCRIPT_(\\d+)__/g,(_,index)=>URL.createObjectURL(new Blob([page.scripts[index]],{type:'text/javascript'}))))})()`;

const diagnostics = `(()=>{
  let count=0;
  function report(message){if(count++<12)parent.postMessage({type:'output-issue',message:String(message).slice(0,320)},'*')}
  addEventListener('error',event=>{
    if(event.target!==window){report('资源加载失败：'+event.target.localName);return}
    report(event.message+'（第 '+event.lineno+' 行）');event.preventDefault();
  },true);
  addEventListener('unhandledrejection',event=>{report(event.reason);event.preventDefault()});
  for(const name of ['pointerdown','keydown','input','wheel'])addEventListener(name,()=>parent.postMessage({type:'output-interaction'},'*'),{once:true,capture:true});
})()`;

export async function htmlPreview(source: string, path: string, files: Pick<Artifact, 'path'>[] | null, read: (path: string) => Promise<Content>, interactive: boolean, warnings: string[] = []) {
  const inert = document.implementation.createHTMLDocument('');
  const template = inert.createElement('template');
  template.innerHTML = source;
  const tree = template.content;
  tree.querySelectorAll('base,meta,iframe,frame,object,embed,portal').forEach(element => element.remove());
  if (!interactive) {
    tree.querySelectorAll('script').forEach(element => element.remove());
    tree.querySelectorAll('a,area').forEach(element => element.removeAttribute('href'));
  }
  const folder = path.slice(0, path.lastIndexOf('/') + 1);
  const available = files && new Set(files.map(item => item.path));
  const scripts: string[] = [];
  let count = 0;
  const resource = async (value: string, pattern: RegExp) => {
    if (!available && /^(?:[\\/]|[a-z]+:)/i.test(value)) return;
    const relative = artifactPath(value.split(/[?#]/)[0]);
    if (!relative || !pattern.test(relative) || (available && !available.has(folder + relative))) return;
    if (++count > 24) throw new Error('关联文件超过 24 个，请下载后查看');
    return read(folder + relative);
  };
  for (const element of tree.querySelectorAll('script,link,img')) {
    const src = element.getAttribute('src');
    if (element.localName === 'script') {
      const type = element.getAttribute('type') || '';
      if (type && !/^(?:module|(?:text|application)\/javascript)$/i.test(type)) continue;
      const code = src === null ? element.textContent : (await resource(src, /\.m?js$/i))?.content;
      if (!code) { if (src && code === undefined) warnings.push(`脚本不可用：${src.slice(0, 160)}`); element.remove(); continue; }
      element.textContent = '';
      element.setAttribute('src', `__BC_SCRIPT_${scripts.length}__`);
      scripts.push(code);
    } else if (element.localName === 'link') {
      if (element.getAttribute('rel') === 'stylesheet') {
        const css = await resource(element.getAttribute('href') ?? '', /\.css$/i);
        if (css) {
          const style = inert.createElement('style');
          style.textContent = css.content.replace(/<\/style/gi, '<\\/style');
          element.replaceWith(style);
        } else warnings.push(`样式不可用：${(element.getAttribute('href') ?? '').slice(0, 160)}`);
      }
      element.remove();
    } else if (src && !src.startsWith('data:')) {
      const image = await resource(src, /\.(png|jpe?g|webp|gif|bmp|svg)$/i);
      if (image) element.setAttribute('src', imageUrl(image));
    }
  }
  if (!interactive) return `<!doctype html><meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; img-src data:; base-uri 'none'; form-action 'none'">${template.innerHTML}`;
  const monitor = `<script src="__BC_SCRIPT_${scripts.length}__"></script>`;
  scripts.push(diagnostics);
  const payload = JSON.stringify({ html: monitor + template.innerHTML, scripts }).replaceAll('&', '&amp;').replaceAll('"', '&quot;').replaceAll('<', '&lt;');
  const policy = "default-src 'none'; script-src blob: 'sha256-EHR9AqsNnmvz2pHdDOqmGZ+9mq8CJaUEM/eaCb7R7Rc='; style-src 'unsafe-inline'; img-src data:; base-uri 'none'; form-action 'none'; worker-src 'none'";
  return `<!doctype html><meta charset="utf-8"><meta http-equiv="Content-Security-Policy" content="${policy}"><meta name="referrer" content="no-referrer"><script data-page="${payload}">${bootstrap}</script>`;
}
