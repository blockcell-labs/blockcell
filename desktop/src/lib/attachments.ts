import { API } from './api';
import type { ContextRef } from './types';

const MIB = 1024 * 1024;

export function validPath(path: string): boolean {
  return !/^[a-z]:/i.test(path) && !/[\\\x00-\x1f\x7f]/.test(path) &&
    path.split('/').every(part => !!part.trim() && part !== '.' && part !== '..');
}

function checkFile(file: File): void {
  if (!validPath(file.name) || file.name.includes('/')) throw new Error('文件名不合法');
  if (file.size > 10 * MIB) throw new Error(`${file.name} 超过单文件 10 MiB 限制`);
}

export function checkAttachments(refs: ContextRef[]): void {
  const files = refs.filter(ref => ref.kind === 'file');
  if (files.length > 8) throw new Error('每条消息最多 8 个附件');
  let total = 0;
  for (const ref of files) {
    if (ref.localFile) checkFile(ref.localFile);
    else if (!ref.path || !validPath(ref.path)) throw new Error('附件必须位于当前工作区');
    const bytes = ref.localFile?.size ?? ref.bytes ?? 0;
    if (bytes > 10 * MIB) throw new Error('单文件不能超过 10 MiB');
    total += bytes;
  }
  if (total > 20 * MIB) throw new Error('附件合计不能超过 20 MiB');
}

export async function uploadWorkspaceFile(file: File, directory: string, agent: string, signal?: AbortSignal) {
  checkFile(file);
  const path = directory === '.' ? file.name : `${directory}/${file.name}`;
  if (!validPath(path)) throw new Error('工作区路径不合法');
  const content = await new Promise<string>((resolve, reject) => {
    const reader = new FileReader();
    reader.onerror = () => reject(new Error('读取本地文件失败'));
    reader.onload = () => {
      const result = String(reader.result);
      if (!result.includes(',')) return reject(new Error('无法编码附件'));
      resolve(result.slice(result.indexOf(',') + 1));
    };
    reader.readAsDataURL(file);
  });
  if (signal?.aborted) throw new Error('已取消上传');
  const receipt = await API.uploadFile(path, content, agent, signal);
  if (receipt.status !== 'uploaded' || receipt.path !== path) throw new Error(receipt.error || '网关未确认文件路径');
  return path;
}
