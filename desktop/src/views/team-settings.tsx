import { useState } from 'react';
import { createPortal } from 'react-dom';
import { Dropdown } from '../components/Dropdown';
import { SettingRow, Switch } from '../components/fields';
import { Icon } from '../components/icons';
import { Modal } from '../components/ui';
import type { ConfigDocument } from '../lib/api';
import { providerNames, selectedModels } from '../lib/config';
import { store } from '../lib/store';
import { builtins, colors, copyMember, icons, teamConfig, teamError, templates, type Member, type Team } from '../lib/team';
import './team.css';

type Props = {doc: ConfigDocument; disabled: boolean; change: (team: Team) => void};
type Draft = Member | 'lead' | 'templates';
const modes = [{value:'auto', label:'智能协作'}, {value:'solo', label:'单智能体'}];
const strategies = [{value:'balanced', label:'按需分工'}, {value:'parallel', label:'优先并行'}, {value:'minimal', label:'尽量独立完成'}];
const colorNames = {blue:'蓝', violet:'紫', green:'绿', cyan:'青', amber:'黄', rust:'橙'};

function Avatar({role}: {role?: Member}) {
  return <span className="role-avatar" style={{color:role ? colors[role.color] : 'var(--rust)'}}><Icon name={role?.icon ?? 'i-spark'} /></span>;
}

function replaceRole(team: Team, role: Member): Team {
  const members = team.members.filter(item => item.id !== role.id);
  return {...team, members:members.length === team.members.length ? [...members, role] : team.members.map(item => item.id === role.id ? role : item)};
}

function Editor({team, initial, doc, change, disabled, close}: Props & {team: Team; initial: Member | 'lead'; close: () => void}) {
  const lead = initial === 'lead';
  const [role, setRole] = useState(lead ? {...templates[0], name:team.leadName, prompt:team.leadPrompt} : initial);
  const [strategy, setStrategy] = useState(team.strategy);
  const [expanded, expand] = useState(false);
  const [pinned, pin] = useState(!!(role.provider || role.model));
  const providers = providerNames(doc).filter(name => selectedModels(doc, name).length);
  const models = providers.includes(role.provider) ? selectedModels(doc, role.provider) : [];
  const update = (patch: Partial<Member>) => setRole({...role, ...patch});
  const next = lead ? {...team, leadName:role.name.trim(), leadPrompt:role.prompt, strategy} : replaceRole(team, pinned ? role : {...role, provider:'', model:''});
  const problem = pinned && !models.includes(role.model) ? '请选择有效的服务商和模型，或跟随会话' : teamError(next);
  const apply = () => { if (!disabled && !problem) change(next); };
  const back = () => expanded ? expand(false) : close();
  const title = lead ? '编辑主智能体' : team.members.some(item => item.id === role.id) ? '编辑智能体' : '新建智能体';
  return <div onKeyDown={event => {
    if (event.key === 'Enter' && (event.metaKey || event.ctrlKey) && !event.nativeEvent.isComposing && !event.defaultPrevented) {
      event.preventDefault(); apply();
    }
  }}>
    <Modal title={expanded ? '编辑提示词' : title} width={expanded ? 860 : 680} onClose={back} footer={<>
      <small className={problem ? 'role-warning' : 'role-muted'}>{problem || '应用到草稿后，点击设置页的保存按钮生效'}</small><span className="spacer" />
      <button className="btn" onClick={back}>{expanded ? '返回' : '取消'}</button>
      <button className="btn primary" title="⌘ / Ctrl + Enter" disabled={disabled || !!problem} onClick={apply}>应用</button>
    </>}>
      <div className="role-form">
        {!expanded && <>
          <div className="role-line"><Avatar role={lead ? undefined : role} />
            <input data-initial-focus className="set-input" aria-label="角色名称" placeholder="智能体名称" maxLength={32} value={role.name} onChange={event => update({name:event.target.value})} />
            {!lead && <span className="role-alias">@{role.name || '名称'}</span>}
          </div>
          {lead ? <><SettingRow title="分工偏好" desc="仅影响智能协作，不覆盖手动指定的角色" right={<Dropdown label="分工偏好" items={strategies} value={strategy} choose={setStrategy} />} />
            <small>主智能体负责理解需求、分配任务和汇总结果。模型与权限跟随当前会话。</small></> : <>
            <div className="role-line role-picker">
              {(Object.keys(icons) as Member['icon'][]).map(icon => <button key={icon} title={icons[icon]} aria-label={icons[icon]} aria-pressed={role.icon === icon} onClick={() => update({icon})}><Icon name={icon} /></button>)}
              <span className="spacer" />
              {(Object.keys(colors) as Member['color'][]).map(color => <button key={color} title={colorNames[color]} aria-label={colorNames[color]} aria-pressed={role.color === color} onClick={() => update({color})}><i style={{background:colors[color]}} /></button>)}
            </div>
            <label>职责说明 <small>主智能体依据它决定何时分配任务</small>
              <input className="set-input" maxLength={256} placeholder="例如：检查代码改动，定位回归风险" value={role.description} onChange={event => update({description:event.target.value})} /></label>
            <div>执行模型<div className="role-pair">
              <button aria-pressed={!pinned} onClick={() => pin(false)}>跟随会话<small>使用当前对话的模型</small></button>
              <button aria-pressed={pinned} onClick={() => pin(true)}>指定模型<small>任务及读取内容会发送到该服务商</small></button>
            </div></div>
            {pinned && (providers.length ? <div className="role-pair">
              <Dropdown searchable variant="standard" label="服务商" placeholder={role.provider || '选择服务商'} items={providers.map(value => ({value,label:value}))} value={role.provider} choose={provider => update({provider, model:provider === role.provider ? role.model : ''})} />
              <Dropdown searchable variant="standard" label="执行模型" placeholder={role.model || '选择模型'} items={models.map(value => ({value,label:value}))} value={role.model} choose={model => update({model})} />
            </div> : <button className="btn" onClick={() => {close(); store.setFilter('settings','model');}}>暂无可用模型，前往模型设置（放弃本次编辑）</button>)}
            <div>文件权限<div className="role-pair">
              <button aria-pressed={!role.writable} onClick={() => update({writable:false})}>只读<small>搜索、阅读和分析文件</small></button>
              <button aria-pressed={role.writable} onClick={() => update({writable:true})}>范围内编辑<small>仅限受信任项目中分配的路径</small></button>
            </div><small>沿用会话审批，协作智能体不能执行 Shell 命令。</small></div>
          </>}
        </>}
        <div><div className="role-line">{lead ? '补充指令' : '角色提示词'}<small>{lead ? '如何协调和汇总' : '收到任务后如何执行'}</small><span className="spacer" /><small>{role.prompt.length}/4000</small>
          <button className="icon-btn" aria-label={expanded ? '还原' : '放大'} onClick={() => expand(!expanded)}><Icon name={expanded ? 'i-restore' : 'i-expand'} /></button></div>
          <textarea key={String(expanded)} autoFocus={expanded} aria-label="提示词" className="set-input" style={{height:expanded ? '52vh' : 110}} maxLength={4000} value={role.prompt} onChange={event => update({prompt:event.target.value})} placeholder={builtins.some(item => item.id === role.id) ? '留空使用内置提示词' : '输入执行要求、输出格式或注意事项'} /></div>
      </div>
    </Modal>
  </div>;
}

export function TeamSettings({doc, disabled, change}: Props) {
  const team = teamConfig(doc);
  const [draft, edit] = useState<Draft>();
  const [query, search] = useState('');
  const close = () => edit(undefined);
  const full = team.members.length >= 32;
  const searchable = team.members.length > 6;
  const visible = team.members.filter(role => !searchable || [role.name, role.description, role.provider, role.model].join(' ').toLowerCase().includes(query.trim().toLowerCase()));
  const enabled = team.members.filter(role => role.enabled).length;
  const providers = providerNames(doc);
  async function action(value: string, role: Member) {
    if (value === 'edit') edit(role);
    if (value === 'duplicate') edit(copyMember(role, team));
    if (value === 'restore') edit({...builtins.find(item => item.id === role.id)!, enabled:role.enabled});
    if (value === 'copy') {
      try { await navigator.clipboard.writeText(`@${role.name}`); store.toast('已复制 @名称'); }
      catch { store.toast('复制失败，请手动复制'); }
    }
    if (value === 'delete' && await store.confirmDialog({title:`删除「${role.name}」？`, body:'保存后将无法再分配新任务，已有会话不会删除。', danger:true, confirmLabel:'删除'})) {
      change({...team, members:team.members.filter(item => item.id !== role.id)});
    }
  }
  return <section id="set-team">
    <div className="role-line"><div><b>智能体</b><p>配置分工与执行模型，聊天时输入 @ 指定协作成员。</p></div><span className="spacer" />
      <button className="btn primary" disabled={disabled || full} title={full ? '最多 32 个角色' : undefined} onClick={() => edit('templates')}><Icon name="i-plus" />新建智能体</button></div>
    <div className="role-line role-lead"><Avatar /><div><b>{team.leadName}</b> <span className="role-tag">主控</span>
      <p>理解需求、分配任务并汇总结果 · {enabled} 位协作成员已启用</p><small>跟随会话模型与权限 · {strategies.find(item => item.value === team.strategy)?.label}</small></div>
      <span className="spacer" /><button className="btn" disabled={disabled} onClick={() => edit('lead')}>编辑主智能体</button></div>
    <div className="role-line"><b>协作智能体</b><small>已启用 {enabled} / {team.members.length}</small><span className="spacer" />
      {searchable && <input type="search" className="set-input" placeholder="搜索名称、职责或模型" aria-label="搜索智能体" value={query} onChange={event => search(event.target.value)} />}</div>
    <div className="role-grid">
      {visible.map(role => {
        const builtin = builtins.some(item => item.id === role.id);
        const missing = role.provider && (!providers.includes(role.provider) || !selectedModels(doc,role.provider).includes(role.model));
        return <article key={role.id} className="role-card" data-off={!role.enabled}>
          <div className="role-line"><Avatar role={role} /><div><b>{role.name}</b><small>@{role.name}</small></div><span className="spacer" />
            <Switch label={`启用${role.name}`} on={role.enabled} disabled={disabled} onToggle={() => change(replaceRole(team, {...role, enabled:!role.enabled}))} />
            <Dropdown label={`${role.name}更多操作`} className="role-more" disabled={disabled} icon="i-more" variant="ghost" choose={value => void action(value,role)} items={[
              {value:'edit',label:'编辑'}, {value:'duplicate',label:'创建副本',disabled:full}, {value:'copy',label:'复制 @名称'},
              builtin ? {value:'restore',label:'恢复内置默认值'} : {value:'delete',label:'删除智能体',warning:true},
            ]} /></div>
          <p title={role.description}>{role.description || '尚未填写职责说明'}</p>
          <div className="role-route" title={`${role.provider} ${role.model}`}>{role.provider ? `${role.provider} / ${role.model}` : '跟随会话模型'}</div>
          <div className="role-line"><span className="role-tag">{role.writable ? '范围内编辑' : '只读'}</span>{!role.enabled && <small>已停用</small>}<span className="spacer" />
            <button disabled={disabled} aria-label={`编辑${role.name}`} className={`role-edit${missing ? ' role-warning' : ''}`} onClick={() => edit(role)}>{missing ? '模型不可用 · 重新选择' : '编辑'}</button></div>
        </article>;
      })}
      {!visible.length && <p>{team.members.length ? '没有匹配的智能体' : '还没有协作成员，选择模板即可创建。'}</p>}
    </div>
    <b>协作设置</b>
    <div className="panel role-options">
      <SettingRow title="新会话默认模式" desc="可在聊天输入框单独切换，不影响已有会话" right={<Dropdown label="默认模式" value={team.defaultMode} items={modes} choose={defaultMode => change({...team, defaultMode})} disabled={disabled} />} />
      <SettingRow title="最大并发数" desc="自动编程使用通用成员，默认 3 人、最多 4 人，同时受此上限约束。指定角色请用 @。" right={<Dropdown label="并发数" disabled={disabled} value={String(team.maxParallel)} items={[1,2,3,4,5].map(count => ({value:String(count), label:`${count} 个任务`}))} choose={value => change({...team, maxParallel:Number(value)})} />} />
    </div>
    {draft && createPortal(draft === 'templates' ? <Modal title="新建智能体" sub="选择起点，下一步可调整全部配置" width={680} onClose={close}>
      <div className="role-templates">{templates.map(item => <button key={item.name} onClick={() => edit(copyMember(item,team))}><Avatar role={item} /><b>{item.name || '空白智能体'}</b><small>{item.description || '从头定义角色与职责'}</small></button>)}</div>
    </Modal> : <Editor initial={draft} doc={doc} team={team} disabled={disabled} close={close} change={next => {change(next); search(''); close();}} />, document.body)}
  </section>;
}
