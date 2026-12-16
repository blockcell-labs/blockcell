import { useState } from 'react';
import { artifactPath, primaryArtifact, type Artifact } from '../lib/artifacts';
import { assignedTasks, relativeFile } from '../lib/collaboration';
import { checksAfterWrite } from '../lib/chat-output';
import { store, useApp } from '../lib/store';
import { folderLabel, workspaceFile } from '../lib/native-files';
import { dirOf } from '../lib/format';
import type { ChatMessage } from '../lib/types';
import { pathAction } from '../features/project/Workbench';
import { useProjectKey } from './team-activity';
import { IconButton } from './CopyButton';

type Props = { msg: ChatMessage; files: Artifact[]; root?: string };

export function TeamDelivery(props: Props) {
  useApp();
  const key = useProjectKey(props.root);
  const tools = props.msg.tools ?? [];
  const tasks = assignedTasks(tools, store.teamTasks(tools));
  if (tasks.some(task => !task.terminal)) return null;
  const members = tasks.flatMap(({collaboration}) => key && collaboration?.project === key ? collaboration.files.filter(relativeFile) : []);
  return <Delivery {...props} members={members} />;
}

export function Delivery({msg, files, root, members = []}: Props & {members?: string[]}) {
  const [expanded, expand] = useState(false);
  const tools = msg.tools ?? [];
  const changes = tools.flatMap(tool => tool.changes ?? []);
  const paths = new Map<string,string>();
  for (const change of changes) {
    const raw = change.path.replaceAll('\\', '/');
    const path = artifactPath(root && raw.startsWith(`${root}/`) ? raw.slice(root.length + 1) : raw);
    if (path) paths.set(path, change.action);
  }
  for (const file of files) paths.set(file.path, file.action);
  for (const path of members) if (!paths.has(path)) paths.set(path,'修改');
  if (!paths.size) return null;
  const project = root && store.output.project?.root === root ? store.output.project : undefined;
  const coding = [...paths.keys()].some(path => !/\.(md|txt|html?|pdf|docx?|xlsx?|pptx?|csv|png|jpe?g|gif|webp|svg)$/i.test(path));
  const checks = checksAfterWrite(tools);
  const writes = tools.filter(tool => tool.changes?.length);
  const countable = !members.length && writes.length === paths.size && changes.length === paths.size && writes.every(tool => tool.createdLines !== undefined && tool.changes?.[0].action === '新增');
  const first = primaryArtifact(files);
  const items = [...paths];
  return <section className="delivery" aria-label="本轮交付">
    <div><strong>{coding ? '本轮变更' : '本轮产出'} · {paths.size} 个文件</strong>
      {countable && <span>+{writes.reduce((sum, tool) => sum + tool.createdLines!, 0)} 行</span>}
      {checks.map(check => <span key={check}>{check}</span>)}
      {coding && !checks.length && <span>无已确认的验证结果</span>}
    </div>
    {items.slice(0, expanded ? undefined : 3).map(([path, action]) => {
      const file = files.find(item => item.path === path);
      return <button key={path} title={path} disabled={action === '删除' || (!project && !file)} onClick={() => {
        if (project && store.output.project === project && (file?.project || members.includes(path))) {
          project.locationRequest = {path, line:1}; store.setInspTab('project'); project.update();
        } else if (file) store.openArtifact(path);
      }}><small>{action}</small>{path}</button>;
    })}
    <div>
      {paths.size > 3 && <button aria-expanded={expanded} onClick={() => expand(!expanded)}>{expanded ? '收起' : coding ? '查看全部变更' : '查看全部文件'}</button>}
      {first && <button onClick={() => store.openArtifact(first.path)}>查看产出</button>}
      {project?.status && <button onClick={() => { project.command = 'git'; store.setInspTab('project'); project.update(); }}>打开 Git</button>}
      {first && <IconButton icon="i-folder" label={folderLabel} onClick={() => {
        if (!first.project) void workspaceFile(store.getSnapshot().agentId, dirOf(first.path), 'open_directory');
        else if (project && store.output.project === project) void pathAction(project, first.path, 'reveal');
      }} />}
    </div>
  </section>;
}
