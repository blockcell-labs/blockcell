import { useEffect, useState, useSyncExternalStore } from 'react';
import { useMenuFocus } from '../../components/focus';
import { Icon } from '../../components/icons';
import { store, useApp } from '../../lib/store';
import type { Project } from './model';
import { association, lastProjectChat } from './sessions';
import { choose, navigateProject } from './navigator';
import { Popup, pathAction, type Point } from './Workbench';
import './project.css';

function useChatKey() {
  const { activeId, agentId, sessions } = useApp();
  return { agentId, chat: sessions.find(session => session.id === activeId)?.chatId || activeId };
}

export function ProjectMenu({ context, attach, live, disabled }: {
  context: () => void; attach: () => void; live: boolean; disabled: boolean;
}) {
  const [open, toggle] = useState(false);
  const menu = useMenuFocus(open, () => toggle(false));
  return <div className="project-menu">
    <button type="button" className="chip-btn" aria-label="添加上下文或项目" aria-haspopup="menu" aria-expanded={open} disabled={disabled} onClick={event => { event.currentTarget.focus(); toggle(!open); }}><Icon name="i-plus" /></button>
    {open && <div ref={menu} role="menu" onClick={() => toggle(false)}>
      <button type="button" role="menuitem" onClick={() => choose()}><Icon name="i-folder" />{store.output.project ? '显示项目' : '打开项目文件夹…'}</button>
      <button type="button" role="menuitem" onClick={attach} disabled={!live}><Icon name="i-clip" />添加附件</button>
      <button type="button" role="menuitem" onClick={context}><Icon name="i-plus" />引用上下文</button>
    </div>}
  </div>;
}

export function ProjectBar({ project }: { project: Project }) {
  useSyncExternalStore(project.subscribe, project.snapshot);
  const { status, info } = project;
  const { agentId, chat } = useChatKey();
  useEffect(() => {
    if (!project.running) return;
    const timer = setInterval(() => {
      if (!document.hidden && project.running) void project.review.load();
    }, 1800);
    return () => clearInterval(timer);
  }, [project, project.running]);
  useEffect(() => {
    if (!info.recentId) return;
    association(chat, agentId, info.recentId);
    lastProjectChat(agentId, info.recentId, chat);
  }, [chat, agentId, info]);
  useEffect(() => {
    let active = true, pending = false;
    const timer = setInterval(async () => {
      if (document.hidden || pending || project.running || project.busy) return;
      pending = true;
      try {
        const hidden = (slot: number) => !project.consoleOpen || slot !== project.slot;
        if (project.terminals.some((item, slot) => item.running && hidden(slot))) {
          const generations = project.terminals.map(item => item.generation);
          const running = await project.call<boolean[]>('console_statuses');
          if (active && !project.busy) project.terminals.forEach((item, slot) => {
            if (hidden(slot) && item.generation === generations[slot] && item.running && running[slot] === false) {
              project.shellExited(slot);
            }
          });
        }
        const paths = [...project.tabs.map(tab => tab.path), ...project.expanded].slice(0, 128);
        const next = await project.call<string>('revision', JSON.stringify(paths));
        if (active && !project.busy && !project.running && next !== project.diskRevision) {
          project.diskRevision = next;
          await project.synchronize();
        }
      } catch { if (active) { project.info.watching = false; project.update(); } clearInterval(timer); }
      finally { pending = false; }
    }, 1200);
    return () => { active = false; clearInterval(timer); };
  }, [project]);
  async function detach() {
    if (project.running || project.busy) return store.toast('请等待项目任务结束');
    if (project.dirty) return store.toast('请先保存或关闭项目中的修改');
    if (project.snippets.length && !await store.confirmDialog({ title: '移除代码引用？', body: '解除关联将清空尚未发送的项目代码引用。', confirmLabel: '解除关联', danger: true })) return;
    if (project.consoleRunning && !store.sharedProject(store.output) && !await store.confirmDialog({ title: '停止项目命令？', body: '解除关联将停止终端中的前台命令和开发服务。', confirmLabel: '停止并解除', danger: true })) return;
    if (store.output.project !== project || project.running || project.busy || project.dirty) return;
    association(chat, agentId, null);
    store.releaseProject(store.output);
    if (store.getSnapshot().inspTab === 'project') store.setInspTab('run');
    else store.setInspector(store.getSnapshot().inspector);
  }
  const [point, popup] = useState<Point>();
  async function forget() {
    if (!await store.confirmDialog({ title: '忘记此项目的信任？', body: `下次打开 ${info.name} 时将重新询问。当前已打开的项目不受影响。`, confirmLabel: '忘记信任', danger: false })) return;
    try { await project.call('forget_trust'); info.temporaryTrust = true; project.update(); store.toast('下次打开此项目时将重新询问'); }
    catch (reason) { store.toast(String(reason)); }
  }
  return <div className="project-bar">
    <button type="button" aria-label="项目菜单" aria-expanded={!!point} onClick={event => {
      const rect = event.currentTarget.getBoundingClientRect(); popup({x:rect.left,y:rect.bottom});
    }} title={info.trusted ? '当前对话在此目录执行，仍遵循会话审批' : '本地只读浏览，AI 工具仍使用默认工作区'}>
      <Icon name="i-folder" /><b>{info.name}</b>{!info.trusted && '只读'}<Icon name="i-chev-d" />
    </button>
    {point && <Popup point={point} close={() => popup(undefined)} items={[
      !!status && [`${status.branch} · ${status.files.length} 项变更`, () => { project.command = 'git'; store.setInspTab('project'); project.update(); }],
      ['显示项目', () => store.setInspTab('project')],
      ['在 Finder 中打开', () => pathAction(project,'','reveal')], ['复制项目路径', () => pathAction(project,'','absolute')],
      ['切换项目…', () => void navigateProject()],
      ['新建普通会话', () => store.newSession(false)],
      info.trusted && !info.temporaryTrust && ['忘记此项目的信任', forget], ['解除项目关联', detach],
    ]} />}
    {project.snippets.map(item => <span className="snippet-chip" key={item.content} title={item.content}>
      <Icon name="i-code" /><span>{item.label}</span><button type="button" aria-label={`移除 ${item.label}`} onClick={() => { project.snippets = project.snippets.filter(other => other !== item); project.update(); }}><Icon name="i-x" /></button>
    </span>)}
  </div>;
}
