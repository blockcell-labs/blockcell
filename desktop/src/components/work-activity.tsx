import { useLayoutEffect, useRef, useState } from 'react';
import { store } from '../lib/store';
import type { ChatMessage, ToolCall } from '../lib/types';
import { workRow } from '../lib/work-log';
import { validPath } from '../lib/attachments';
import { RunElapsed } from './run-elapsed';
import { collectArtifacts } from '../lib/artifacts';
import { codingActivity, latestPlan } from '../lib/tool-events';
import { redact } from '../lib/approval';
import { Icon } from './icons';

const steps = new Map([
  ['apply_patch', '修改文件'], ['grep', '搜索内容'], ['glob', '查找文件'], ['exec', '运行命令'],
  ['write_file', '写入文件'], ['edit_file', '修改文件'], ['read_file', '读取文件'],
  ['list_dir', '查看目录'], ['shell', '运行命令'], ['shell_run', '运行命令'], ['web_fetch', '读取网页'],
]);

function progressSummary(msg: ChatMessage) {
  if (msg.workSummary) return msg.workSummary;
  const tools = msg.tools ?? [];
  const plan = latestPlan(tools) ?? msg.plan;
  const current = plan?.find(step => step.status === 'in_progress');
  return current ? redact(`当前计划：${current.title}`) : '';
}

function WorkLog({ tools, limit, root }: { tools: ToolCall[]; limit: number; root?: string }) {
  const [expanded, toggle] = useState(false);
  const list = useRef<HTMLDivElement>(null);
  const following = useRef(true);
  const open = expanded && tools.length > limit;
  useLayoutEffect(() => {
    if (!open) following.current = true;
    else if (following.current && list.current) list.current.scrollTop = list.current.scrollHeight;
  }, [open, tools.length]);
  return <div className="work-log">
    <div className="work-rows" ref={list} onScroll={({currentTarget: element}) => {
      following.current = element.scrollHeight - element.clientHeight - element.scrollTop < 8;
    }}>
      {(open ? tools : tools.slice(-limit)).map(tool => {
        const {action, target, detail, path, title, line} = workRow(tool, root);
        const available = path && validPath(path) && tool.status === 'ok' && root === store.output.project?.root;
        const split = path ? target.lastIndexOf('/') + 1 : 0;
        const label = split ? <><span>{target.slice(0, split)}</span><span>{target.slice(split)}</span></> : target;
        return <div className={`work-row ${tool.status}`} key={tool.id}>
          <span className="work-mark" aria-label={tool.status === 'ok' ? '成功' : detail}>
            {tool.status === 'ok' ? '✓' : tool.status === 'fail' ? '×' : tool.status === 'run' ? '' : '–'}
          </span>
          <span>{action}</span>
          {available ? <button className="work-target" title={title} onClick={() => {
            const project = store.output.project;
            if (root !== project?.root) return;
            if (!project) return store.previewAttachment(path);
            project.locationRequest = {path, line: line ?? 1};
            store.setInspTab('project');
            project.update();
          }}>{label}</button> : <span className="work-target" title={title}>{label}</span>}
          <span>{detail}</span>
        </div>;
      })}
    </div>
    {tools.length > limit && <button className="work-more" aria-expanded={open} onClick={() => toggle(!open)}>
      已执行 {tools.length} 次操作 · {open ? '收起' : '展开'} <Icon name="i-chev-r" />
    </button>}
  </div>;
}

function WorkSummary({ text }: { text: string }) {
  const [expanded, toggle] = useState(false);
  const content = useRef<HTMLSpanElement>(null);
  useLayoutEffect(() => {
    const element = content.current;
    if (element && !expanded) element.scrollTop = element.scrollHeight;
  }, [text, expanded]);
  return <button className="work-summary" aria-expanded={expanded} data-tip={expanded ? '收起工作摘要' : '展开工作摘要'}
    onClick={() => toggle(!expanded)}>
    <span ref={content}>{text}</span><Icon name="i-chev-r" />
  </button>;
}

export function WorkActivity({ msg }: { msg: ChatMessage }) {
  const [collapsed, collapse] = useState(false);
  const preview = msg.activities?.at(-1);
  const files = collectArtifacts([msg], store.output.project?.root);
  const saved = files.filter(file => !file.draft).length;
  const drafts = files.filter(file => file.draft);
  const active = msg.tools?.find(tool => tool.status === 'run');
  const summary = !msg.text.trim() && !preview && !drafts.length ? progressSummary(msg) : '';
  const log = !msg.text.trim() && msg.tools?.filter(tool => !tool.taskId);
  const waiting = !preview && !active && !drafts.length && !msg.text && !msg.workSummary;
  const label = preview ? `${preview.tool === 'edit_file' ? '正在修改' : '正在编写'} ${preview.filename || '文件'}`
    : active ? codingActivity(active) ?? `正在${steps.get(active.name) ?? '处理'}` : drafts.length ? '正在整理文件' : msg.text.trim() ? '正在生成回复' : '思考中';
  return <div className="work-activity">
    <button className="run-hint" onClick={() => { store.output.runTarget = msg.id; store.setInspTab('run'); }}>
      <span className="work-star" aria-hidden="true">✳</span>{label}{msg.startedAt && <> · <RunElapsed since={msg.startedAt} waitingSince={waiting ? msg.lastToolAt ?? msg.startedAt : undefined} /></>} ›
    </button>
    {summary && <WorkSummary text={summary} />}
    {log && log.length > 0 && <WorkLog tools={log} root={msg.projectTurn} limit={preview || drafts.length ? 3 : summary ? 4 : 6} />}
    {!!drafts.length && <div className="draft-progress">
      <span>已保存 {saved} 份 · {drafts.length} 份草稿</span>
      {drafts.slice(-3).map(file => <button key={file.path} data-tip={file.path} onClick={() => store.openArtifact(file.path)}>{file.name} · {file.action}</button>)}
    </div>}
    {!drafts.length && preview && preview.count > 0 && <div className="work-preview">
      <button disabled={!preview.lines.length} aria-expanded={!collapsed && !!preview.lines.length} onClick={() => collapse(!collapsed)}>
        已接收 {preview.count.toLocaleString()} 个字符 {preview.lines.length ? (collapsed ? ' · 展开代码' : ' · 收起代码') : ''}
      </button>
      {!collapsed && !!preview.lines.length && <pre>{preview.lines.slice(-5).map((line, index) =>
        <span key={index} className={line.startsWith('+ ') ? 'added' : line.startsWith('− ') ? 'removed' : ''}>{line || ' '}</span>)}</pre>}
    </div>}
  </div>;
}
