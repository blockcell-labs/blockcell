import { useEffect, useState, useSyncExternalStore } from 'react';
import type { ChatMessage } from '../lib/types';
import { supportsPackages, type PreviewResult } from './packages';
import type { PluginManifest } from '../../plugin-sdk';
import type { Project } from '../features/project/model';
import { store, useApp } from '../lib/store';
import { formatBytes } from '../lib/format';
import { ActionMenu } from '../components/page-actions';
import { recentAction } from '../features/project/navigator';
import { PluginBadge } from './plugin-icon';
import { PluginDetails } from './details';
import { checkedNames, diagnosticLocation, pluginBatch, previewDiagnostic, projectInstallIssue, repairPrompt, sessionPlugin, type PluginEntry } from './project';
import './project-card.css';

interface Snapshot { manifest: PluginManifest; digest: string; size: number; runnable: boolean }

export function PluginProposal({ message }: { message: ChatMessage }) {
  const { activeId, messages, localPackages, plugins, running } = useApp();
  const [busy, setBusy] = useState(false);
  const tool = message.tools?.slice().reverse().find(entry => entry.name === 'plugin_project' && entry.status === 'ok' && entry.body.includes('awaiting_desktop_confirmation'));
  if (!tool || !supportsPackages() || store.historyOnly || store.output.project || plugins.safeMode) return null;
  let names: string[];
  let edit: boolean;
  try {
    const request = JSON.parse(tool.body);
    if (request.status !== 'awaiting_desktop_confirmation') return null;
    if (request.proposal === 'list') return <section className="panel project-plugin">
      <strong>已安装插件 · {localPackages.length}</strong>
      {localPackages.map(item => <div key={item.manifest.id} className="plugin-progress-row"><span>{item.manifest.name}</span><span>v{item.manifest.version}</span></div>)}
      <button className="btn" onClick={() => store.setView('plugins')}>打开插件中心</button>
    </section>;
    if (!['create', 'open'].includes(request.proposal)) return null;
    names = checkedNames(request.names);
    edit = request.proposal === 'open';
    if (edit && names.length !== 1) return null;
  } catch { return null; }
  const prompt = messages[activeId]?.slice().reverse().find(entry => entry.role === 'user')?.text;
  if (!prompt) return null;
  async function prepare() {
    const matches = localPackages.filter(item => item.manifest.name === names[0] && item.source !== 'unknown');
    if (edit && matches.length !== 1) return store.toast('没有找到唯一的同名插件，请从插件中心选择要修改的插件');
    setBusy(true);
    try {
      const draft = await store.preparePlugin(edit ? matches[0] : undefined, names, new AbortController().signal);
      if (draft && store.getSnapshot().activeId === activeId) store.send(`按原需求继续${edit ? '修改' : '创建'}插件：${names.join('、')}。\n${prompt}`, [], undefined, undefined, true);
    } catch (reason) { store.toast(String(reason)); }
    finally { setBusy(false); }
  }
  return <section className="panel project-plugin">
    <strong>{edit ? '修改插件' : '创建插件'} · {names.join('、')}</strong>
    <span>确认项目后才会开始写入插件文件。</span>
    <button className="btn primary" disabled={busy || running} onClick={prepare}>{edit ? '修改插件项目' : '创建插件项目'}</button>
  </section>;
}

export function ProjectPlugin({ message }: { message: ChatMessage }) {
  const { agentId, activeId, sessions } = useApp();
  const project = store.output.project;
  if (!project?.info.trusted || store.historyOnly) return null;
  const chat = sessions.find(item => item.id === activeId)?.chatId ?? activeId;
  const draft = sessionPlugin(agentId, chat, project.info.recentId ?? project.info.id);
  if (!draft) return null;
  let batch: PluginEntry[];
  try { batch = pluginBatch(draft); } catch { return <p role="alert">项目关联已损坏，请检查本机插件项目。</p>; }
  if (batch.length && message.streaming) return <BatchProgress project={project} batch={batch} message={message} />;
  if (message.streaming) return null;
  if (batch.length) return <div aria-label="插件成果">{batch.map(entry => <PluginCard key={`${project.info.id}:${entry.draft}`} project={project} draft={entry.draft} chat={chat} name={entry.name} />)}</div>;
  return <PluginCard key={`${project.info.id}:${draft}`} project={project} draft={draft} chat={chat} />;
}

function BatchProgress({ project, batch, message }: { project: Project; batch: PluginEntry[]; message: ChatMessage }) {
  const [valid, setValid] = useState<string[]>([]);
  const changes = message.tools?.flatMap(tool => tool.changes ?? []) ?? [];
  const ids = batch.map(item => item.draft).join(',');
  useEffect(() => {
    let active = true;
    const timer = setTimeout(async () => {
      const results = await Promise.all(ids.split(',').map(draft => project.call('plugin_check', draft).then(() => draft, () => '')));
      if (active) setValid(results.filter(Boolean));
    }, 250);
    return () => { active = false; clearTimeout(timer); };
  }, [project, ids, changes.length]);
  return <section className="panel project-plugin" role="status">
    <strong>插件项目 · {valid.length} / {batch.length} 已通过校验</strong>
    {batch.map(entry => <div key={entry.draft} className="plugin-progress-row"><span>{entry.name}</span>
      <span>{valid.includes(entry.draft) ? '校验通过' : changes.some(change => change.path.includes(`plugin-${entry.draft}/`)) ? '正在生成' : '等待生成'}</span></div>)}
  </section>;
}

function PluginCard({ project, draft, chat, name }: { project: Project; draft: string; chat: string; name?: string }) {
  const prefix = name ? `plugin-${draft}/` : '';
  const { agentId, localPackages, packageBusy, plugins } = useApp();
  const [previewing, setPreviewing] = useState(false);
  const [check, setCheck] = useState<{ digest: string; result: PreviewResult }>();
  const [details, setDetails] = useState(false);
  useSyncExternalStore(project.subscribe, project.snapshot);
  const [snapshot, setSnapshot] = useState<Snapshot>();
  const [error, setError] = useState('');
  const [attempt, setAttempt] = useState(0);
  const blocked = project.running || project.busy || project.dirty;
  useEffect(() => {
    let active = true;
    setSnapshot(undefined);
    setError('');
    if (!blocked) void project.call<Snapshot>('plugin_check', draft).then(result => {
      if (active) setSnapshot(result);
    }).catch(reason => { if (active) setError(String(reason)); });
    return () => { active = false; };
  }, [project, draft, blocked, attempt, project.treeVersion]);
  const candidate = localPackages.find(item => item.manifest.id === snapshot?.manifest.id);
  const owner = candidate?.origin?.recent === project.info.recentId && candidate?.origin?.agent === agentId ? candidate.origin.chat : chat;
  const issue = projectInstallIssue(candidate, agentId, owner, project.info.recentId);
  const installed = issue ? undefined : candidate;
  const same = !!installed && installed.digest === snapshot?.digest;
  const conflict = installed && !same && installed.manifest.version === snapshot?.manifest.version;
  const preview = check && check.digest === snapshot?.digest ? check.result : undefined;
  const diagnostic = previewDiagnostic(preview);
  function run(kind: 'installProject' | 'exportProject' | 'previewProject') {
    if (blocked || !snapshot || project !== store.output.project) return;
    if (kind === 'installProject' && issue) return;
    const recent = project.info.recentId;
    const origin = kind === 'installProject' && recent ? { agent: agentId, chat: owner, recent } : undefined;
    if (kind === 'previewProject') setPreviewing(true);
    void store.managePackages({ kind, snapshot: { project: project.info.id, draft, digest: snapshot.digest, origin } }, result => {
      if (result !== 'cancelled') setCheck({ digest: snapshot.digest, result });
    })
      .finally(() => { if (kind === 'previewProject') setPreviewing(false); });
  }
  function showSource() {
    const path = conflict || /清单|manifest\.json|插件标识/.test(error) ? 'manifest.json' : 'main.js';
    project.locationRequest = { path: prefix + path, line: Number(diagnosticLocation(error)?.[1] ?? 1) };
    store.setInspTab('project');
    project.update();
  }
  const manifest = snapshot?.manifest;
  const recent = project.info.recentId;
  return <section className="panel project-plugin" aria-label="项目插件">
    <div className="plugin-card-heading">
      <PluginBadge manifest={manifest ?? { id: draft, name: name ?? project.info.name }} />
      <div>
        <strong>{manifest?.name ?? name ?? project.info.name}</strong>
        {manifest && <small>v{manifest.version} · {same ? installed.enabled ? '已启用' : '已安装' : installed ? `已安装 v${installed.manifest.version}` : '源码校验通过'}{preview === 'ready' && ' · 预览启动通过'}</small>}
        {manifest?.description && <p>{manifest.description}</p>}
      </div>
      <ActionMenu label="更多操作">
        <button role="menuitem" disabled={!manifest} onClick={() => setDetails(true)}>插件详情</button>
        <button role="menuitem" onClick={showSource}>查看源码</button>
        <button role="menuitem" disabled={!recent} onClick={() => recent && void recentAction(recent, 'reveal').catch(reason => store.toast(String(reason)))}>打开项目目录</button>
        <button role="menuitem" disabled={blocked || packageBusy} onClick={() => setAttempt(value => value + 1)}>重新校验</button>
      </ActionMenu>
    </div>
    {details && manifest && snapshot && <PluginDetails manifest={manifest} source="本地项目" close={() => setDetails(false)}>
      <section><h3>项目文件</h3>
        <dl className="plugin-facts">
          <dt>项目目录</dt><dd>{project.root}{prefix && `/${prefix}`}</dd>
          <dt>安装包大小</dt><dd>{formatBytes(snapshot.size)}</dd>
        </dl>
      </section>
      <p className="plugin-hint">预览将替换当前插件窗口。分享前请检查源码中的敏感信息。</p>
    </PluginDetails>}
    {blocked ? <span>请先保存文件并等待项目操作完成。</span> : error ? <span role="alert">校验未通过：{error}</span> : !snapshot ?
      <span role="status">正在检查插件包…</span> : <>
        {plugins.safeMode && <span>安全模式下不可预览。</span>}
        {!snapshot.runnable && <span role="alert">仅支持管理，请检查工作区视图声明及脚本、样式大小。</span>}
        {issue && <span role="alert">{issue}</span>}
        {conflict && <span role="alert">同版本内容不同，请先更新清单中的版本号。</span>}
        {diagnostic && !conflict && <span role="alert">{diagnostic.message}</span>}
      </>}
    <div className="plugin-card-actions">
      {!blocked && (error || conflict) && <button className="btn" onClick={showSource}>查看错误</button>}
      {!blocked && (error || conflict || diagnostic?.repair) && <button className={diagnostic?.repair && !conflict ? 'btn' : 'btn primary'} onClick={() => {
        if (project !== store.output.project || !project.insert) return store.toast('请回到原项目会话后重试');
        const prompt = conflict ? '请为当前插件递增清单版本号，保留原插件标识，不安装或运行插件。'
          : diagnostic?.repair ? `插件${diagnostic.message}。${diagnostic.repair}请在原目录修复，保留标识和已有功能，不安装或运行插件。` : repairPrompt(error);
        project.insert((name ? `仅修改「${name}」插件（${prefix}）：` : '') + prompt);
      }}>让 AI 修复</button>}
      {snapshot && !blocked && !conflict && <>
        <button className="btn" disabled={!snapshot.runnable || packageBusy || plugins.safeMode} aria-busy={previewing} onClick={() => run('previewProject')}>
          {previewing ? '正在启动预览…' : '预览插件'}
        </button>
        <button className="btn" disabled={packageBusy} onClick={() => run('exportProject')}>导出 ZIP</button>
        {same && installed.runnable ? <button className="btn primary" disabled={packageBusy || plugins.safeMode} onClick={() => void store.managePackages({kind: installed.enabled ? 'open' : 'enable', id: installed.manifest.id, revision: installed.revision})}>
          {installed.enabled ? '打开插件' : '启用插件'}
        </button> : <button className="btn primary" disabled={!!issue || packageBusy || same || conflict} onClick={() => run('installProject')}>
          {issue ? '无法安装' : same ? '已安装' : installed ? '更新插件' : '安装插件'}
        </button>}
      </>}
    </div>
  </section>;
}
