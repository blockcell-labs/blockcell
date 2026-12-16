import { useState } from 'react';
import { store } from '../lib/store';
import type { ChatMessage } from '../lib/types';
import { RunElapsed } from './run-elapsed';
import { collectArtifacts } from '../lib/artifacts';

const steps = new Map([
  ['write_file', '写入文件'], ['edit_file', '修改文件'], ['read_file', '读取文件'],
  ['list_dir', '查看目录'], ['shell', '运行命令'], ['shell_run', '运行命令'], ['web_fetch', '读取网页'],
]);

export function WorkActivity({ msg }: { msg: ChatMessage }) {
  const [collapsed, collapse] = useState(false);
  const preview = msg.activities?.at(-1);
  const files = collectArtifacts([msg], store.output.project?.root);
  const saved = files.filter(file => !file.draft).length;
  const drafts = files.filter(file => file.draft);
  const active = msg.tools?.find(tool => tool.status === 'run');
  const recent = msg.tools?.filter(tool => tool.status === 'ok' && steps.has(tool.name)).slice(-2);
  const label = preview ? `${preview.tool === 'edit_file' ? '正在修改' : '正在编写'} ${preview.filename || '文件'}`
    : active ? `正在${steps.get(active.name) ?? '处理'}` : '正在思考';
  return <div className="work-activity">
    <button className="run-hint" onClick={() => store.setInspTab('run')}>
      {label}… {msg.startedAt && <RunElapsed since={msg.startedAt} />} ›
    </button>
    {!!drafts.length && <div className="draft-progress">
      <span>已保存 {saved} 份 · {drafts.length} 份草稿</span>
      {drafts.slice(-3).map(file => <button key={file.path} data-tip={file.path} onClick={() => store.openArtifact(file.path)}>{file.name} · {file.action}</button>)}
    </div>}
    {!drafts.length && preview && preview.count > 0 && <div className="work-preview">
      <button disabled={!preview.lines.length} aria-expanded={!collapsed && !!preview.lines.length} onClick={() => collapse(!collapsed)}>
        已接收 {preview.count.toLocaleString()} 个字符 {preview.lines.length ? (collapsed ? ' · 展开代码' : ' · 收起代码') : ''}
      </button>
      {!collapsed && !!preview.lines.length && <pre>{preview.lines.map((line, index) =>
        <span key={index} className={line.startsWith('+ ') ? 'added' : line.startsWith('− ') ? 'removed' : ''}>{line || ' '}</span>)}</pre>}
    </div>}
    {!drafts.length && !preview && !!recent?.length && <div>已完成：{recent.map(tool => steps.get(tool.name)).join('、')}</div>}
  </div>;
}
