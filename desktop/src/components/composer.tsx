import { Dropdown } from './Dropdown';
import type { CardPlugin } from '../lib/chat-ui';
import { ChatTools, useChatTools } from './chat-tools';
import { ComposerEditor, type ComposerInput } from './composer-editor';
import { colors, composerToken, memberHint, teamConfig, teamMentions, type Member } from '../lib/team';
import { Fragment } from 'react';
import { createContext, useCallback, useEffect, useImperativeHandle, useLayoutEffect, useMemo, useRef, useState, type Ref, type RefObject } from 'react';
import { Icon, type IconName } from './icons';
import { store, useApp } from '../lib/store';
import { MENTIONS, SLASH_COMMANDS, type MentionItem } from '../lib/fixtures';
import type { ContextRef, ModelSelection } from '../lib/types';
import { API } from '../lib/api';
import { library, reference, type Entry } from '../lib/knowledge';
import { isTauri } from '../lib/tauri';
import { ProjectMenu, ProjectBar } from '../features/project/controls';
import { pluginForEdit, pluginNames, wantsPlugin } from '../plugins/project';
import { supportsPackages } from '../plugins/packages';
import { useProjectSearch } from '../features/project/search';
import { checkAttachments, uploadWorkspaceFile } from '../lib/attachments';

const NO_ROLES: Member[] = [];
const KIND_ICON: Record<ContextRef['kind'], IconName> = {
  knowledge: 'i-book',
  file: 'i-file',
  folder: 'i-folder',
  skill: 'i-skill',
  agent: 'i-cell',
};

interface MenuItem {
  group?: string;
  color?: string;
  id: string;
  icon: IconName;
  name: string;
  desc: string;
  ref?: ContextRef;
  insert?: string;
  action?: 'clear';
}

export interface ComposerHandle {
  focus(): void;
  append(text: string): void;
  fromCard(intent: CardPlugin): void;
  quote(text: string): void;
}

export const MessageComposer = createContext<RefObject<ComposerHandle | null> | null>(null);

function ChatModelMenu() {
  const { agentId, conn, savedRevision } = useApp();
  const scope = useMemo(() => ({ agentId, conn, savedRevision }), [agentId, conn, savedRevision]);
  const [poolRoutes, setRoutes] = useState<{ scope: typeof scope; items: ModelSelection[] }>();
  const routes = poolRoutes?.scope === scope ? poolRoutes.items : [];
  const [failed, setFailed] = useState(false);
  const selected = store.chatModel;
  const index = routes.findIndex(route => route.provider === selected?.provider && route.model === selected.model);
  useEffect(() => {
    setFailed(false);
    if (scope.conn !== 'ready') return;
    let active = true;
    API.poolStatus(scope.agentId).then(pool => {
      if (!active) return;
      const unique = new Map<string, ModelSelection>();
      for (const { provider, model } of pool.model_selection ? pool.selection_entries : []) {
        if (provider && model) unique.set(JSON.stringify([provider, model]), { provider, model });
      }
      setRoutes({ scope, items: [...unique.values()] });
    }).catch(() => { if (active) setFailed(true); });
    return () => { active = false; };
  }, [scope]);
  useEffect(() => {
    if (poolRoutes?.scope === scope && selected && index < 0 && selected === store.chatModel) {
      store.setChatModel(null, false);
      store.toast('原会话模型不可用，已切回自动路由');
    }
  }, [scope, poolRoutes, selected, index]);
  return <Dropdown variant="ghost" className="chip-btn model-link" label="会话模型" icon="i-cpu"
    title={selected ? `${selected.provider} · ${selected.model}` : '选择模型，新会话将沿用本次选择'}
    caption={selected?.model ?? (routes.length ? '自动路由' : store.modelLabel)} value={selected ? String(index) : ''}
    searchable={routes.length > 5} choose={value => {
      if (value === 'manage') return store.setView('settings');
      store.setChatModel(value ? routes[Number(value)] : null);
    }} items={[
      { value: '', label: '自动路由' },
      ...(selected && index < 0 ? [{ value: '-1', label: `${selected.model}（未在当前列表中）`, disabled: true }] : []),
      ...routes.map((route, position) => ({ value: String(position), label: route.model, detail: route.provider })),
      ...(failed ? [{ value: 'error', label: '模型列表加载失败', disabled: true }] : []),
      { value: 'manage', label: '管理模型…' },
    ]} />;
}

export function Composer({ ref }: { ref: Ref<ComposerHandle> }) {
  const app = useApp();
  const sendKey = app.enterSends ? '回车' : '⌘⏎';
  const draftKey = JSON.stringify([app.agentId, app.activeId]);
  const roles = useMemo(() => teamConfig(app.config).members.filter(role => role.enabled), [app.config]);
  const choice = store.teamChoice;
  const saved = store.drafts.get(draftKey);
  const [value, setValue] = useState(saved?.value ?? '');
  const mentioned = useMemo(() => [...new Set(teamMentions(value, roles).map(hit => hit.role.id))], [value,roles]);
  const selected = new Set(choice === 'solo' ? [] : choice === 'auto' ? mentioned : [...mentioned,choice]);
  const [quotes, setQuotes] = useState<string[]>(saved?.quotes ?? []);
  const [cardPlugin, setCardPlugin] = useState(saved?.cardPlugin);
  const [chips, setChips] = useState<ContextRef[]>(saved?.chips ?? []);
  const [planOnly, setPlanOnly] = useState(saved?.planOnly ?? false);
  useLayoutEffect(() => {
    if (value || chips.length || quotes.length || cardPlugin) store.drafts.set(draftKey, { value, chips, planOnly, quotes, cardPlugin });
    else store.drafts.delete(draftKey);
  }, [draftKey, value, chips, planOnly, quotes, cardPlugin]);
  const [drag, setDrag] = useState(false);
  const [menu, setMenu] = useState<{ kind: '/' | '@'; query: string; index: number; tokenStart: number; replaceTo?: number } | null>(
    null,
  );
  const areaRef = useRef<ComposerInput>(null);
  const chatTools = useChatTools(menu?.kind === '@' && menu.replaceTo === undefined);
  const fileInput = useRef<HTMLInputElement>(null);
  const transfer = useRef<AbortController | null>(null);
  const [uploading, setUploading] = useState(false);
  const project = store.output.project;
  const pluginMode = supportsPackages() && !planOnly;
  const creating = pluginMode && (!!cardPlugin || wantsPlugin(value));
  const target = pluginMode && !creating ? pluginForEdit(value, app.messages[app.activeId] ?? [], app.localPackages) : undefined;
  const pluginRequest = !!target || creating;
  const matches = useProjectSearch(project, menu?.kind === '@' ? menu.query : undefined);
  const append = useCallback((text: string) => {
      if (transfer.current) return store.toast('请等待附件上传完成');
      setMenu(null);
      setValue(previous => previous ? `${previous}\n${text}` : text);
      areaRef.current?.focus();
  }, []);
  useImperativeHandle(ref, () => ({ focus: () => areaRef.current?.focus(), append, fromCard(intent) {
    if (transfer.current) return store.toast('请等待当前操作完成');
    setMenu(null);
    setCardPlugin(intent);
    areaRef.current?.focus();
  }, quote(text) {
    if (transfer.current) return store.toast('请等待附件上传完成');
    setMenu(null);
    setQuotes(previous => previous.includes(text) ? previous : [...previous, text]);
    areaRef.current?.focus();
  } }), [append]);
  useLayoutEffect(() => {
    if (!project) return;
    project.insert = text => { project.revealChat?.(); append(text); };
    return () => { delete project.insert; };
  }, [project, append]);
  function context() {
    const area = areaRef.current!;
    area.focus();
    setMenu({ kind: '@', query: '', index: 0, tokenStart: area.selectionStart });
  }
  useLayoutEffect(() => () => transfer.current?.abort(), []);
  const dragDepth = useRef(0);
  const [documents, setDocuments] = useState<Entry[]>([]);
  const browsing = app.live && menu?.kind === '@' && /^知识库(?:\/|$)/.test(menu.query);
  useEffect(() => {
    if (!browsing) return;
    const request = new AbortController();
    setDocuments([]);
    library<{entries: Entry[]}>(app.agentId, 'list', {}, request.signal).then(result => {
      if (!request.signal.aborted) setDocuments(result.entries);
    }).catch(error => { if (!request.signal.aborted) store.toast(String(error)); });
    return () => request.abort();
  }, [browsing, app.agentId]);

  const items: MenuItem[] = useMemo(() => {
    if (!menu) return [];
    const q = menu.query.toLowerCase();
    if (browsing) {
      const filter = q.replace(/^知识库\/?/, '');
      const results = documents.filter(entry => entry.path.toLowerCase().includes(filter)).slice(0, 60).map<MenuItem>(entry => ({
        id: `knowledge:${entry.path}`, group: '知识库', icon: entry.folder ? 'i-folder' : 'i-doc', name: entry.path,
        desc: entry.folder ? '包含子目录' : 'Markdown 文档', ref: reference(entry),
      }));
      if (!filter && documents.length) results.push({id:'kb-all', group:'知识库', icon:'i-book', name:'整个知识库', desc:'仅本轮检索全部文档', ref:reference()});
      return results;
    }
    if (menu.kind === '/') {
      return SLASH_COMMANDS.filter((c) => !q || c.name.includes(q) || c.desc.includes(q)).map((c) => ({
        id: c.cmd,
        icon: c.icon as IconName,
        name: c.name,
        desc: c.desc,
        insert: c.insert,
        action: c.action,
      }));
    }
    // 真实模式下引用真实存在的东西：工作区文件 + 已启用的技能；
    // 演示模式才用固定的示例条目
    const mentions: MentionItem[] = app.live
      ? [
          ...app.files
            .filter((f) => !f.isDir && f.path && !f.name.startsWith('.') && f.name.toLowerCase().includes(q))
            .slice(0, 8)
            .map((f) => ({
              id: `file-${f.path}`,
              kind: 'file' as const,
              icon: (f.type === 'sheet' ? 'i-sheet' : f.type === 'doc' ? 'i-doc' : 'i-code') as IconName,
              name: f.name,
              path: f.path,
              bytes: f.bytes,
              desc: `文件 · ${f.size}`,
            })),
          ...app.skills
            .filter((s) => s.status === 'on' && s.rawName)
            .slice(0, 6)
            .map((s) => ({
              id: `skill-${s.rawName}`,
              kind: 'skill' as const,
              icon: 'i-skill' as IconName,
              name: s.name,
              desc: '技能 · 已启用',
            })),
        ]
      : MENTIONS;
    const local = (matches?.items ?? []).slice(0, 6).map<MenuItem>(hit => ({
      id: `project-${hit.path}`, group:'项目文件', icon: hit.folder ? 'i-folder' : 'i-file', name: hit.path,
      desc: `项目${hit.folder ? '目录' : '文件'} · 仅引用路径`,
      insert: `项目${hit.folder ? '目录' : '文件'} ${JSON.stringify(hit.path)} `,
    }));
    const members = roles.filter(role => !q || `${role.name} ${role.id}`.toLowerCase().includes(q))
      .sort((left,right) => Number([right.name.toLowerCase(),right.id].includes(q)) - Number([left.name.toLowerCase(),left.id].includes(q)))
      .map<MenuItem>(role => ({id:`team-${role.id}`, group:'协作智能体', icon:role.icon, color:colors[role.color], name:role.name, desc:memberHint(role),
        ref:{kind:'agent', id:`team-${role.id}`, name:role.name, icon:role.icon}}));
    if (menu.replaceTo !== undefined) return members;
    const picker: MenuItem[] = app.live && '知识库'.startsWith(q) ? [{id:'kb-picker', group:'知识库', icon:'i-book', name:'知识库', desc:'选择文档、文件夹或整个知识库 ›', insert:'@知识库/'}] : [];
    const services = chatTools.services.filter(service => service.enabled &&
      [service.name, 'mcp', ...service.tools].some(name => name.toLowerCase().includes(q)))
      .map<MenuItem>(({name, tools}) => ({id:`mcp:${name}`, group:'MCP 服务', icon:'i-zap', name,
        desc:`优先使用 · ${tools.length} 个工具`, insert:`请优先使用 MCP 服务「${name}」： `}));
    return [...members, ...local, ...picker, ...services, ...mentions
      .filter((m) => !q || m.name.toLowerCase().includes(q))
      .map((m) => ({
        id: m.id,
        group: m.kind === 'skill' ? '技能' : m.kind === 'agent' ? '智能体' : '工作区文件',
        icon: m.icon as IconName,
        name: m.name,
        desc: m.desc,
        ref: { id: m.id, name: m.name, kind: m.kind, icon: m.icon, path: m.path, bytes: m.bytes },
      }))];
  }, [menu, app.live, app.files, app.skills, matches, roles, browsing, documents, chatTools.services]);

  // 真实模式下 @ 菜单需要工作区文件清单，进过一次文件页就有了；没有就顺手拉一次
  useEffect(() => {
    if (menu?.kind !== '@' || !app.live) return;
    if (app.loads.files.at === null) store.refresh('files');
    if (app.loads.skills.at === null) store.refresh('skills');
  }, [menu?.kind, app.live, app.loads.files.at, app.loads.skills.at]);

  // 深链：?menu=/ 或 ?menu=@ 直接展开内联菜单，便于演示与截图验收
  useEffect(() => {
    const menuParam = new URLSearchParams(location.search).get('menu');
    if (menuParam === '/' || menuParam === '@') {
      setMenu({ kind: menuParam, query: '', index: 0, tokenStart: 0 });
    }
  }, []);

  function applyItem(item: MenuItem) {
    if (!menu) return;
    const caret = menu.replaceTo ?? areaRef.current?.selectionStart ?? value.length;
    const member = item.ref?.kind === 'agent' && roles.find(role => `team-${role.id}` === item.id);
    let insert = item.insert ?? '';
    if (item.action === 'clear') {
      store.drafts.delete(draftKey);
      // 真的开一个新会话，而不是往正文里插一段文字
      setMenu(null);
      setValue('');
      setChips([]);
      setQuotes([]);
      setCardPlugin(undefined);
      store.newSession();
      store.toast('已开新会话，上一轮留在左侧列表里');
      return;
    }
    if (member) {
      if (choice === 'solo') {
        store.setTeamChoice('auto');
        store.toast('已切换到智能协作');
      }
      const separate = menu.tokenStart === caret && /[a-z0-9._%+-]$/i.test(value.slice(0,caret));
      insert = `${separate ? ' ' : ''}@${member.name}${menu.replaceTo !== undefined || /^\s/.test(value.slice(caret)) ? '' : ' '}`;
    } else if (menu.kind === '@' && item.ref) {
      const ref = item.ref;
      const kept = chips.filter(chip => ref.kind !== 'knowledge' || chip.kind !== 'knowledge' || (ref.scope !== 'all' && chip.scope !== 'all'));
      if (!kept.some(chip => chip.id === ref.id)) {
        if (ref.kind === 'knowledge' && kept.filter(chip => chip.kind === 'knowledge').length >= 8) return store.toast('每轮最多引用 8 项知识库资料');
        setChips([...kept, ref]);
      }
    }
    areaRef.current?.replace(menu.tokenStart, caret, insert);
    setMenu(item.id === 'kb-picker' ? {...menu, query:'知识库/', index:0} : null);
  }

  async function submit(asChat = false) {
    if (transfer.current) return;
    const snippets = project?.snippets.slice() ?? [];
    const prompt = [cardPlugin?.prompt, value.trim(), ...snippets.map(item => item.content)].filter(Boolean).join('\n\n') || (chips.some(chip => chip.kind === 'file') ? '请查看附件。' : '');
    if (!prompt) return;
    const text = [...quotes.map(quote => quote.replace(/^/gm, '> ')), prompt].join('\n\n');
    const refs = [...chips];
    const createPlugin = pluginRequest && !asChat;
    if (createPlugin && app.plugins.safeMode) return store.toast('请先退出插件安全模式');
    if (createPlugin && refs.some(chip => chip.kind === 'file')) return store.toast('请移除工作区附件后再生成插件');
    if (createPlugin) {
      if (!app.live) return store.toast('请先连接本地网关');
      const origin = store.output;
      const controller = new AbortController();
      transfer.current = controller;
      setUploading(true);
      try {
        const names = cardPlugin ? [cardPlugin.name] : target ? [target.manifest.name] : pluginNames(value);
        const draft = await store.preparePlugin(target, names, controller.signal);
        if (!draft || controller.signal.aborted) return;
        const current = store.getSnapshot();
        if (origin !== store.output || current.agentId !== app.agentId || current.activeId !== app.activeId || current.view !== 'chat') return;
        if (!store.output.project?.info.trusted) return store.toast('只读项目不能生成插件，请信任后再发送');
      } catch (reason) {
        store.toast(`未发送：${reason instanceof Error ? reason.message : String(reason)}`);
        return;
      } finally {
        transfer.current = null;
        if (!controller.signal.aborted) setUploading(false);
      }
    }
    if (project?.info.trusted && refs.some(chip => chip.kind === 'file')) return store.toast('项目执行不使用默认工作区附件，请从项目编辑器引用代码');
    if (refs.some(chip => chip.localFile)) {
      if (app.conn !== 'ready') return store.toast('请在网关连接后发送附件');
      if (app.activeId !== 'new' && !app.messages[app.activeId]) return store.toast('请等待会话历史加载完成');
      const controller = new AbortController();
      transfer.current = controller;
      setUploading(true);
      setMenu(null);
      try {
        checkAttachments(refs);
        for (const [index, chip] of refs.entries()) {
          if (!chip.localFile) continue;
          const path = await uploadWorkspaceFile(chip.localFile, `media/${crypto.randomUUID()}`, app.agentId, controller.signal);
          if (controller.signal.aborted) return;
          const uploaded = { ...chip, localFile: undefined, path };
          refs[index] = uploaded;
          setChips(previous => previous.map(item => item.id === chip.id ? uploaded : item));
        }
        const current = store.getSnapshot();
        if (current.agentId !== app.agentId || current.activeId !== app.activeId || current.view !== 'chat') return;
      } catch (error) {
        if (!controller.signal.aborted) store.toast(`附件未发送：${error instanceof Error ? error.message : String(error)}`);
        return;
      } finally {
        transfer.current = null;
        if (!controller.signal.aborted) setUploading(false);
      }
    }
    if (!store.send(planOnly ? `先给计划，不要执行：${text}` : text, refs, undefined, mentioned, createPlugin)) return;
    if (project && snippets.length) { project.snippets = project.snippets.filter(item => !snippets.includes(item)); project.update(); }
    store.drafts.delete(draftKey);
    setValue('');
    setChips([]);
    setQuotes([]);
    setCardPlugin(undefined);
    setMenu(null);
  }

  function onKeyDown(e: KeyboardEvent) {
    if (e.isComposing || e.keyCode === 229) return;
    if (menu && e.key === 'Escape') {
      e.preventDefault();
      setMenu(null);
      return;
    }
    if (menu && items.length > 0) {
      if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
        e.preventDefault();
        const next = (menu.index + (e.key === 'ArrowDown' ? 1 : -1) + items.length) % items.length;
        setMenu({ ...menu, index: next });
        return;
      }
      if ((e.key === 'Enter' && !e.shiftKey && !e.metaKey && !e.ctrlKey) || e.key === 'Tab') {
        e.preventDefault();
        applyItem(items[menu.index] ?? items[0]);
        return;
      }
    }
    if (browsing && !items.length && e.key === 'Enter' && !e.shiftKey) {
      e.preventDefault();
      return;
    }
    if (e.key === 'Enter' && !e.shiftKey && !e.altKey && (e.metaKey || e.ctrlKey || app.enterSends)) {
      e.preventDefault();
      if (!e.repeat) void submit();
      return;
    }
    if (e.key === 'Escape' && app.running) {
      e.preventDefault();
      store.stop();
    }
  }

  function addFiles(files: FileList | File[]) {
    if (transfer.current) return;
    if (!app.live) return store.toast('演示模式不读取本地附件');
    const next: ContextRef[] = Array.from(files, file => ({
      id: crypto.randomUUID(), name: file.name, kind: 'file', icon: 'i-file', localFile: file, bytes: file.size,
    }));
    try {
      checkAttachments([...chips, ...next]);
      setChips([...chips, ...next]);
      setMenu(null);
    } catch (error) {
      store.toast(error instanceof Error ? error.message : String(error));
    }
  }

  return (
    <div
      className={`composer-wrap${drag ? ' drag' : ''}`}
      onDragEnter={(e) => {
        e.preventDefault();
        dragDepth.current += 1;
        setDrag(true);
      }}
      onDragOver={(e) => e.preventDefault()}
      onDragLeave={(e) => {
        e.preventDefault();
        dragDepth.current -= 1;
        if (dragDepth.current <= 0) setDrag(false);
      }}
      onDrop={(e) => {
        e.preventDefault();
        dragDepth.current = 0;
        setDrag(false);
        if (e.dataTransfer.files.length) addFiles(e.dataTransfer.files);
      }}
    >
      <div className="drop-hint">
        <Icon name="i-clip" />
        松开添加附件，发送时上传到当前智能体工作区
      </div>

      {menu && (items.length > 0 || !menu.query || browsing || menu.kind === '/') && (
        <div className="cmenu show" onMouseDown={event => event.preventDefault()}>
          <div className="cmenu-head">
            {menu.replaceTo !== undefined ? '替换智能体' : menu.kind === '/' ? '指令模板 · ↑↓ 选择 · ⏎ 插入' : '引用上下文 · 文件 / 知识库 / 技能 / 智能体'}
          </div>
          <div className="cmenu-list">
            {items.length === 0 && <div className="p-empty">没有匹配项</div>}
            {items.map((item, i) => (
              <Fragment key={item.id}>
              {item.group && item.group !== items[i-1]?.group && <div className="cm-section">{item.group}</div>}
              <button
                ref={node => { if (node && menu.index === i) node.scrollIntoView({block:'nearest'}); }}
                className={`cm-item${i === menu.index ? ' sel' : ''}`}
                onMouseEnter={() => i !== menu.index && setMenu({ ...menu, index: i })}
                onClick={() => applyItem(item)}
              >
                <Icon name={item.icon} style={{color:item.color}} />
                <span className="cm-name">{item.name}</span>
                {item.ref?.kind === 'agent' && selected.has(item.id.slice(5)) && <span aria-label="已选择">✓</span>}
                <span className="cm-desc" title={item.desc}>{item.desc}</span>
              </button>
              </Fragment>
            ))}
          </div>
          <div className="cmenu-foot">Esc 关闭 · 输入关键字过滤</div>
        </div>
      )}

      <form
        className="composer"
        onSubmit={(e) => {
          e.preventDefault();
          submit();
        }}
      >
        {project && <ProjectBar project={project} />}
        {cardPlugin ? <div className="reply-quote">
          <Icon name="i-folder" /><span title={cardPlugin.prompt}>{planOnly ? '规划插件' : '制作插件'} · {cardPlugin.name}</span>
          <button type="button" className="icon-btn" disabled={uploading} aria-label="移除插件引用" onClick={() => setCardPlugin(undefined)}><Icon name="i-x" /></button>
        </div> : pluginRequest && <div className="reply-quote">
          <Icon name="i-folder" /><span>{target ? target.source === 'project' ? `修改「${target.manifest.name}」的原项目 · 已安装 v${target.manifest.version}` : `改编「${target.manifest.name}」的项目副本，保留原插件` : '自动创建独立插件项目，完成后可预览、安装或导出'}</span>
          <button type="button" className="btn" disabled={uploading} onClick={() => void submit(true)}>普通发送</button>
        </div>}
        {quotes.map((quote, index) => <div key={index} className="reply-quote">
          <Icon name="i-quote" /><span title={quote}>{quote}</span>
          <button type="button" className="icon-btn" disabled={uploading} aria-label="移除引用" onClick={() => setQuotes(previous => previous.filter(item => item !== quote))}><Icon name="i-x" /></button>
        </div>)}
        <div className={`ctx-chips${chips.length ? ' has' : ''}`}>
          {chips.some(chip => chip.kind === 'knowledge') && <small>仅本轮 · 相关片段将发送至所选模型</small>}
          {chips.map((chip) => {
            return <span className="ctx-chip" key={chip.id} title={chip.path ?? chip.name}>
              <Icon name={KIND_ICON[chip.kind]} />
              <span>{chip.name}</span>
              {chip.localFile && <small>{uploading ? '上传中' : '发送时上传'}</small>}
              <button type="button" disabled={uploading} aria-label={`移除 ${chip.name}`} onClick={() => setChips((prev) => prev.filter((c) => c.id !== chip.id))}>
                <Icon name="i-x" />
              </button>
            </span>;
          })}
        </div>

        <ComposerEditor ref={areaRef} readOnly={uploading} value={value} roles={choice === 'solo' ? NO_ROLES : roles}
          files={addFiles} keyDown={onKeyDown} closeMenu={() => setMenu(null)}
          replaceMember={(tokenStart,replaceTo) => setMenu({kind:'@',query:'',index:0,tokenStart,replaceTo})}
          change={(text,caret) => {
            setValue(text);
            const token = caret === null ? null : composerToken(text.slice(0,caret), roles);
            setMenu(token ? {...token,index:0} : null);
          }}
          placeholder={`描述任务，或拖入文件…（/ 指令，@ 引用，${sendKey}发送${app.enterSends ? '，Shift+回车换行' : ''}）`}
        />

        <div className="composer-bar">
          <input type="file" multiple hidden ref={fileInput} onChange={event => {
            if (event.target.files?.length) addFiles(event.target.files);
            event.target.value = '';
          }} />
          {!project && <button type="button" className="chip-btn" aria-label="选择附件" title="选择附件 · 发送时上传，每个最多 10 MiB"
            disabled={!app.live || uploading} onClick={() => fileInput.current?.click()}>
            <Icon name="i-clip" />
          </button>}
          {isTauri() && /Mac/.test(navigator.platform)
            ? <ProjectMenu context={context} attach={() => fileInput.current?.click()} live={app.live} disabled={uploading} />
            : <button type="button" className="chip-btn" title="添加上下文" disabled={uploading} onClick={context}><Icon name="i-plus" /></button>}

          {project ? <button className="chip-btn project-plan" type="button" disabled={uploading} aria-pressed={planOnly}
            title={planOnly ? '只出计划，点击切换为执行' : '正常执行，点击切换为只出计划'} onClick={() => setPlanOnly(!planOnly)}>
            {planOnly ? '只出计划' : '执行'}
          </button> : <div className="seg">
            {(
              [
                [false, '执行'],
                [true, '只出计划'],
              ] as const
            ).map(([id, label]) => (
              <button
                key={label}
                disabled={uploading}
                type="button"
                className={planOnly === id ? 'on' : ''}
                aria-pressed={planOnly === id}
                onClick={() => setPlanOnly(id)}
                title={
                  id
                    ? '只出计划不执行工具：正文会带上「先给计划，不要执行」'
                    : '正常执行，每一步都按准入链判断'
                }
              >
                {label}
              </button>
            ))}
          </div>}

          {chatTools.ready && <ChatTools key={draftKey} tools={chatTools} focusComposer={() => areaRef.current?.focus()}/>}
          <ChatModelMenu key={app.agentId} />
          <Dropdown variant="ghost" className="chip-btn team-choice" label="协作模式" icon="i-cell" value={choice}
            title="按会话选择协作方式，也可在消息中 @多个智能体" choose={value => {
              if (value !== ':manage') return store.setTeamChoice(value);
              store.setView('settings'); store.setFilter('settings','team');
            }}
            caption={choice === 'auto' ? (selected.size ? `智能协作 · ${selected.size}` : '智能协作') : choice === 'solo' ? '单智能体' : roles.find(role => role.id === choice)?.name ?? '重新选择'}
            items={[{value:'solo',label:'单智能体',detail:'仅主智能体执行'}, {value:'auto',label:'智能协作',detail:'按需分工，可 @多位角色'},
              ...roles.map(role => ({value:role.id, label:role.name, icon:role.icon, iconColor:colors[role.color], group:'指定智能体', detail:role.model ? `${role.provider} / ${role.model}` : '跟随会话'})),
              {value:':manage',label:'管理智能体',icon:'i-settings',group:'设置'}]} />

          <span className={`queue-chip${app.queued ? ' show' : ''}`}>已排队 {app.queued}</span>

          <span className="spacer" />

          <Dropdown variant="ghost" className={`chip-btn permission-mode${store.fullAccess ? ' full' : ''}`}
            label="会话权限" icon="i-shield" caption={store.permissionLabel} value={store.fullAccess ? 'full_access' : 'default'}
            title={store.fullAccess ? '当前会话免逐项审批，切换为默认权限即可撤销' : '按网关策略确认敏感操作'}
            disabled={!app.live || app.conn !== 'ready' || store.permissionBusy} choose={value => void store.setFullAccess(value === 'full_access')}
            items={[{ value: 'default', label: '默认权限', detail: '按安全策略确认敏感操作' },
              { value: 'full_access', label: '完全访问', detail: '当前会话免逐项审批', warning: true }]} />

          {app.running ? (
            <>
              <button
                type="button"
                className="chip-btn"
                title={`排队发送，当前任务结束后自动执行 · ${sendKey}`}
                disabled={uploading}
                onClick={() => void submit()}
              >
                <Icon name="i-send" />
                排队
              </button>
              <button type="button" className="send stop" title="停止生成 ⌘." onClick={() => store.stop()}>
                <Icon name="i-stop" />
              </button>
            </>
          ) : (
            <button type="submit" className="send" title={`发送 ${sendKey}`} disabled={uploading}>
              <Icon name="i-send" />
            </button>
          )}
        </div>
      </form>
    </div>
  );
}
