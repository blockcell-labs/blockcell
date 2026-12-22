import { useEffect, useMemo, useState } from 'react';
import { useDialogFocus } from '../components/focus';
import { Icon, type IconName } from '../components/icons';
import { store, useApp } from '../lib/store';
import { NAV } from '../lib/nav';
import { resolveView } from '../plugins/registry';
import { pluginActions } from '../plugins/actions';
import { PluginIcon } from '../plugins/plugin-icon';
import { matchesHistory, readAgents } from '../lib/history';
import { listModel } from '../lib/view-meta';
import { bindings, shortcuts } from './use-shortcuts';

interface Entry {
  id: string;
  group: string;
  icon: IconName;
  iconPath?: string;
  label: string;
  hint?: string;
  sessionId?: string;
  kbd?: string;
  run: () => void;
}

export function CommandPalette() {
  const app = useApp();
  const [query, setQuery] = useState('');
  const [index, setIndex] = useState(0);
  const [recent, setRecent] = useState<string[]>([]);
  const dialog = useDialogFocus(app.palette, () => store.setPalette(false));
  const help = ['?', '？', '快捷键'].includes(query.trim());

  const entries = useMemo<Entry[]>(() => {
    if (!app.palette || help) return [];
    const actions: Entry[] = [
      {
        id: 'a-new',
        group: '操作',
        icon: 'i-plus',
        ...shortcuts.create,
      },
      {
        id: 'a-search', group: '操作', icon: 'i-search', ...shortcuts.search,
      },
      {
        id: 'a-theme',
        group: '操作',
        icon: app.theme === 'dark' ? 'i-sun' : 'i-moon',
        label: app.theme === 'dark' ? '切换到浅色主题' : '切换到深色主题',
        kbd: shortcuts.theme.kbd,
        run: shortcuts.theme.run,
      },
      {
        id: 'a-insp',
        group: '操作',
        icon: 'i-sidebar',
        label: app.inspector ? '收起检查器' : '展开检查器',
        kbd: shortcuts.inspector.kbd,
        run: shortcuts.inspector.run,
      },
      {
        id: 'a-density',
        group: '操作',
        icon: 'i-more',
        label: app.density === 'cozy' ? '切换到紧凑密度' : '切换到舒适密度',
        run: () => store.setDensity(app.density === 'cozy' ? 'compact' : 'cozy'),
      },
      {
        id: 'a-tray',
        group: '操作',
        icon: 'i-tray',
        label: '打开工作动态',
        kbd: shortcuts.tray.kbd,
        run: shortcuts.tray.run,
      },
      {
        // 和系统托盘菜单里的「停止生成并取消列表中的任务」同一条路径，浏览器里也能用
        id: 'a-stop-tasks',
        group: '操作',
        icon: 'i-stop',
        label: '停止生成并取消列表中的任务',
        run: () => void store.stopLoadedTasks(),
      },
    ];

    const project = app.view === 'chat' && store.output.project;
    if (project) for (const [action, label, kbd] of [['search', '项目快速打开', '⌘P'], ['terminal', '切换项目终端', '⌘`']] as const) {
      actions.push({ id: `project-${action}`, group: '项目', icon: 'i-folder', label, kbd, run: () => {
        if (store.output.project !== project) return;
        project.command = action; store.setInspTab('project'); project.update();
      } });
    }
    const sessions: Entry[] = app.sessions.map((s) => ({
      id: `s-${s.id}`,
      group: '会话',
      icon: 'i-chat',
      label: s.title,
      hint: s.preview,
      sessionId: s.id,
      run: () => store.selectSession(s.id),
    }));

    const tasks: Entry[] = app.tasks.map((t) => ({
      id: `t-${t.id}`,
      group: '任务',
      icon: 'i-tasks',
      label: t.title,
      hint: `${t.stateLabel} · ${t.agent}`,
      // 有会话就直接跳进那条会话（能看过程），没有才退到任务列表
      run: () => {
        if (t.sessionId) return store.openTaskSession(t);
        store.setView('tasks');
        store.setFilter('tasks', 'all');
        store.setPageQuery(t.id);
      },
    }));

    const pages: Entry[] = NAV.filter(item => resolveView(item.id, app.plugins) === item.id).map((n) => ({
      id: `p-${n.id}`,
      group: '页面',
      icon: n.icon,
      label: `打开${n.label}`,
      kbd: n.kbd,
      run: () => store.setView(n.id),
    }));

    const sections: Entry[] = (listModel('settings', app)?.rows ?? []).map(section => ({
      id: `settings-${section.id}`, group: '设置', icon: section.icon,
      label: `设置 · ${section.name}`, hint: section.meta,
      run: () => {
        store.setView('settings');
        store.setPageQuery('');
        store.setFilter('settings', section.id);
      },
    }));
    const agents: Entry[] = readAgents(app.config).filter(agent => agent.id !== app.agentId).map(agent => ({
      id: `agent-${agent.id}`, group: '智能体', icon: 'i-cell', label: `切换智能体 · ${agent.name}`,
      hint: agent.id, run: () => store.setAgent(agent.id),
    }));
    const files: Entry[] = app.files.filter(file => !file.name.startsWith('.')).map(file => ({
      id: `file-${file.path ?? file.name}`, group: '当前目录', icon: file.isDir ? 'i-folder' : 'i-file',
      label: file.name, hint: file.path ?? file.source,
      run: () => {
        store.setView('files');
        store.setFilter('files', 'all');
        store.setPageQuery(file.name);
      },
    }));
    const available = actions.filter(action => action.id !== 'a-insp' || app.view === 'chat');
    const plugins: Entry[] = pluginActions(app.localPackages, app.plugins.safeMode).map(({ action, ...entry }) => ({
      ...entry, group: '插件', icon: 'i-files', run: () => void store.managePackages(action),
    }));
    return [...available, ...pages, ...plugins, ...sections, ...agents, ...sessions, ...tasks, ...files];
  }, [app.palette, help, app.config, app.agentId, app.files, app.sessions, app.tasks, app.theme, app.inspector, app.density, app.view, app.plugins, app.localPackages]);

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    if (!q) {
      const pinned = recent.flatMap(id => {
        const entry = entries.find(item => item.id === id);
        return entry ? [{ ...entry, group: '最近使用' }] : [];
      });
      return [...pinned, ...entries.filter(entry => !recent.includes(entry.id))].slice(0, 60);
    }
    const terms = q.split(/\s+/);
    return entries.filter(entry => {
      const text = `${entry.group} ${entry.label} ${entry.hint ?? ''}`.toLowerCase();
      return terms.every(term => text.includes(term) ||
        (entry.sessionId && matchesHistory(app.messages[entry.sessionId], term)));
    }).slice(0, 60);
  }, [entries, query, app.messages, recent]);

  useEffect(() => {
    if (app.palette) {
      setQuery('');
      setIndex(0);
    }
  }, [app.palette]);

  useEffect(() => {
    setIndex((i) => Math.min(i, Math.max(0, filtered.length - 1)));
  }, [filtered.length]);

  useEffect(() => {
    dialog.current?.querySelector('.p-item.sel')?.scrollIntoView({ block: 'nearest' });
  }, [dialog, index, query, app.palette]);

  if (!app.palette) return null;

  const run = (entry?: Entry) => {
    if (!entry) return;
    if (entry.id.startsWith('p-') || entry.id.startsWith('settings-')) {
      setRecent(previous => [entry.id, ...previous.filter(id => id !== entry.id)].slice(0, 4));
    }
    store.setPalette(false);
    entry.run();
  };

  let lastGroup = '';

  return (
    <div
      className="overlay show"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) store.setPalette(false);
      }}
    >
      <div className="palette" role="dialog" aria-label="命令面板" aria-modal="true" ref={dialog} tabIndex={-1}>
        <div className="palette-input">
          <Icon name="i-search" />
          <input
            value={query}
            aria-label="搜索命令和内容"
            placeholder="搜索命令、会话、设置或文件，输入 ? 查看快捷键"
            onChange={(e) => {
              setQuery(e.target.value);
              setIndex(0);
            }}
            onKeyDown={(e) => {
              if (e.nativeEvent.isComposing || e.nativeEvent.keyCode === 229) return;
              if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
                e.preventDefault();
                if (!filtered.length) return;
                setIndex((i) => (i + (e.key === 'ArrowDown' ? 1 : -1) + filtered.length) % filtered.length);
              } else if (e.key === 'Enter' && !e.repeat) {
                e.preventDefault();
                run(filtered[index]);
              }
            }}
          />
          <span className="kbd">esc</span>
        </div>

        <div className="palette-list" tabIndex={help ? 0 : undefined}>
          {help && bindings.map(binding => (
            <div className="shortcut-row" key={binding.kbd}>{binding.label}<kbd>{binding.kbd}</kbd></div>
          ))}
          {!help && filtered.length === 0 && <div className="p-empty">没有匹配「{query}」的结果</div>}
          {filtered.map((entry, i) => {
            const header = entry.group !== lastGroup ? entry.group : null;
            lastGroup = entry.group;
            return (
              <div key={entry.id}>
                {header && <div className="p-group">{header}</div>}
                <button
                  className={`p-item${i === index ? ' sel' : ''}`}
                  onMouseMove={() => setIndex(i)}
                  onClick={() => run(entry)}
                >
                  <PluginIcon path={entry.iconPath} fallback={entry.icon} />
                  <span className="p-label">{entry.label}</span>
                  {entry.hint ? <span className="p-hint">{entry.hint}</span> : null}
                  {entry.kbd && <span className="p-kbd">{entry.kbd}</span>}
                </button>
              </div>
            );
          })}
        </div>

        <div className="palette-foot">
          <span>{help ? '清空搜索返回命令列表' : '↑↓ 选择 · ⏎ 执行'}</span>
          <span>esc 关闭</span>
          <span className="spacer" />
          {!help && <span>{filtered.length === 60 ? '前 60 条结果' : `${filtered.length} 条结果`}</span>}
        </div>
      </div>
    </div>
  );
}
