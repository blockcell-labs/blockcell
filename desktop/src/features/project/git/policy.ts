import type { Change } from '../model';

export function syncState(ahead: number | null, behind: number | null) {
  return { known: ahead !== null && behind !== null, diverged: !!ahead && !!behind,
    synced: ahead === 0 && behind === 0, canPush: !!ahead && behind === 0 };
}

export const countLabel = (count?: number | null) => count ? count > 99 ? '99+' : String(count) : '';
export const syncKey = (name: string, branch: string, url: string) => JSON.stringify([name, branch, url]);
export const fetchDue = (last: number | undefined, now: number) => last === undefined || now - last >= 300_000;

const sensitivePath = /(^|\/)(\.env(?:\.|$)|\.ssh\/|\.aws\/|\.gnupg\/|\.(npmrc|netrc)$|id_(rsa|ed25519|ecdsa|dsa)|credentials(?:\.|$)|secrets?(?:\.|\/|$))|\.(key|pem|p12|pfx|jks)$/i;

export function stageWarning(files: Change[], add = true) {
  const reasons = new Set<string>();
  for (const { code, path } of files) {
    if (code.includes('U') || code === 'AA' || code === 'DD') reasons.add('将标记冲突为已解决');
    else if (code !== '??' && !code.includes(' ')) reasons.add(add ? '将覆盖部分暂存内容' : '将取消部分暂存内容');
    if (add && sensitivePath.test(path)) reasons.add('可能包含敏感文件');
  }
  return [...reasons].join('，');
}

export function safePatch(path: string, patch: string) {
  if (sensitivePath.test(path)
    || /-----BEGIN [^\n]*PRIVATE KEY|(?:password|api[_-]?key|secret|access[_-]?token|authorization)["']?\s*[:=]\s*\S|\b(?:sk-|ghp_)[a-zA-Z0-9_-]{12,}/i.test(patch)) {
    throw Error(`暂存差异可能包含敏感信息，未发送：${path}`);
  }
  if (!patch || patch.includes('GIT binary patch') || /^Binary files .+ differ$/m.test(patch)) throw Error(`无法读取文本差异：${path}`);
  return patch;
}
