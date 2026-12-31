import { lazy, useEffect, useState } from 'react';
import { Markdown } from '../../components/markdown';
import { PreviewImage } from '../preview/PreviewImage';
import { htmlPreview } from '../../lib/preview';
import type { Project, Tab } from './model';
import '../preview/preview.css';

const Pdf = lazy(() => import('../preview/Pdf'));

export default function Preview({ project, tab, interactive = false }: { project: Project; tab: Tab; interactive?: boolean }) {
  const [data, set] = useState<string | Uint8Array>();
  const [error, fail] = useState('');
  const ext = tab.path.split('.').pop()!.toLowerCase();
  useEffect(() => {
    let active = true;
    async function load() {
      if (tab.media) {
        const encoded = await project.call<string>('media', tab.path);
        if (ext === 'pdf') return Uint8Array.from(atob(encoded), character => character.charCodeAt(0));
        const mime = ext === 'jpg' ? 'jpeg' : ext === 'ico' ? 'x-icon' : ext;
        return `data:image/${mime};base64,${encoded}`;
      }
      if (ext === 'svg') return `data:image/svg+xml;charset=utf-8,${encodeURIComponent(tab.text)}`;
      if (/^html?$/.test(ext)) {
        let total = 0;
        return htmlPreview(tab.text, tab.path, null, async path => {
          if (!active) throw Error('预览已关闭');
          const suffix = path.split('.').pop()!.toLowerCase();
          const image = !['js', 'mjs', 'css', 'svg'].includes(suffix);
          const content = await project.call<string>(image ? 'media' : 'read', path);
          total += content.length;
          if (total > 16 * 1024 * 1024) throw Error('关联资源过大，请缩小预览范围');
          const mime = suffix === 'svg' ? 'svg+xml' : suffix === 'jpg' ? 'jpeg' : suffix;
          return { path, content, encoding: image ? 'base64' : 'utf8', mime_type: `image/${mime}` };
        }, interactive && project.info.trusted);
      }
      return tab.text;
    }
    set(undefined); fail('');
    load().then(value => { if (active) set(value); }).catch(reason => { if (active) fail(String(reason)); });
    return () => { active = false; };
  }, [project, tab, ext, tab.text, interactive ? 0 : project.treeVersion, interactive]);
  if (data === undefined) return <p>{error || '正在加载预览…'}</p>;
  if (typeof data !== 'string') return <Pdf bytes={data} />;
  if (tab.media || ext === 'svg') return <PreviewImage className="project-image" alt={tab.path} src={data}
    name={tab.path.split('/').pop()!} path={tab.path} project={project} />;
  if (/^html?$/.test(ext)) return <iframe className="project-html" title={interactive ? '交互预览' : '静态预览'} sandbox={interactive && project.info.trusted ? 'allow-scripts' : ''} referrerPolicy="no-referrer" srcDoc={data} />;
  return <div className="output-content project-markdown"><Markdown text={data} preview /></div>;
}
