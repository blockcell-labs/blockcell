import { useRef, type ImgHTMLAttributes, type RefObject } from 'react';
import { ContextTarget } from '../../components/context-menu';
import { finder, workspaceFile } from '../../lib/native-files';
import { store } from '../../lib/store';
import { isTauri } from '../../lib/tauri';
import type { Project } from '../project/model';
import { pathAction } from '../project/Workbench';

async function copyImage(image: HTMLImageElement | null) {
  if (!image?.naturalWidth || !image.naturalHeight) return store.toast('图片尚未加载');
  if (image.naturalWidth * image.naturalHeight > 32 * 1024 * 1024) return store.toast('图片太大，请另存为文件');
  try {
    const canvas = document.createElement('canvas');
    canvas.width = image.naturalWidth;
    canvas.height = image.naturalHeight;
    const context = canvas.getContext('2d');
    if (!context) throw Error();
    context.drawImage(image, 0, 0);
    const png = new Promise<Blob>((resolve, reject) => canvas.toBlob(blob => blob ? resolve(blob) : reject(), 'image/png'));
    await navigator.clipboard.write([new ClipboardItem({ 'image/png': png })]);
    store.toast('图片已复制');
  } catch { store.toast('图片复制失败，请检查剪贴板权限或另存为文件'); }
}

type Props = ImgHTMLAttributes<HTMLImageElement> & {
  imageRef?: RefObject<HTMLImageElement | null>; name: string; path?: string; project?: Project; agent?: string;
};

export function PreviewImage({ imageRef, name, path, project, agent, ...props }: Props) {
  const local = useRef<HTMLImageElement>(null);
  const image = imageRef ?? local;
  function save() {
    if (path && agent && !project) return void store.downloadFile(path);
    if (!image.current) return;
    const link = document.createElement('a');
    link.href = image.current.src;
    link.download = name;
    link.click();
  }
  function fileAction(action: 'copy_path' | 'reveal_file') {
    if (!path) return;
    if (project) return pathAction(project, path, action === 'copy_path' ? 'absolute' : 'reveal');
    if (agent) return workspaceFile(agent, path, action);
  }
  return <ContextTarget label="图片操作" items={[
    ['复制图片', () => void copyImage(image.current)],
    !!path && ['复制路径', () => fileAction('copy_path')],
    ['图片另存为…', save, !path && /\.tiff?$/i.test(name)],
    !!path && (isTauri() || !!project) && [`在 ${finder} 中显示`, () => fileAction('reveal_file')],
  ]}><img ref={image} {...props} /></ContextTarget>;
}
