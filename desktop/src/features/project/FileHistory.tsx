import { useEffect, useState } from 'react';
import type { Project, Tab } from './model';
import { Dropdown } from '../../components/Dropdown';

interface Commit { id: string; date: string; title: string; author: string }

export function FileHistory({ project, tab, load, close }: {
  project: Project; tab: Tab; load: (text: string) => void; close: () => void;
}) {
  const [commits, list] = useState<Commit[]>();
  const [id, select] = useState('');
  const [version, show] = useState<{ text: string; patch: string; disk: string }>();
  const [error, fail] = useState('');
  useEffect(() => {
    let active = true;
    list(undefined); select(''); show(undefined); fail('');
    project.call<Commit[]>('file_history', tab.path).then(items => {
      if (active) { list(items); select(items[0]?.id ?? ''); }
    }).catch(reason => { if (active) fail(String(reason)); });
    return () => { active = false; };
  }, [project, tab]);
  useEffect(() => {
    if (!id) return;
    let active = true;
    async function read() {
      const text = await project.call<string>('file_version', tab.path, { base: id });
      if (!active) return;
      const diff = await project.call<{ patch: string; disk: string }>('draft', tab.path, { text });
      if (active) show({ text, ...diff });
    }
    void read().catch(reason => { if (active) fail(String(reason)); });
    return () => { active = false; };
  }, [project, tab, id]);
  return <section className="project-history">
    <div className="project-tools">
      <Dropdown label="文件历史版本" placeholder="历史版本" value={id} choose={value => { show(undefined); fail(''); select(value); }}
        items={(commits ?? []).map(item => ({ value: item.id, label: `${item.date} · ${item.id.slice(0, 7)} · ${item.title} · ${item.author}` }))} />
      <button disabled={!version || version.disk !== tab.base || tab.saving || tab.conflict || project.busy || project.running} onClick={() => version && load(version.text)}>载入草稿</button>
      <button onClick={close}>关闭历史</button>
    </div>
    <small>磁盘 → 历史版本 · 当前路径最近 30 次提交</small>
    <pre className="project-patch">{error || (commits?.length === 0 ? '没有文件历史' : !version ? '加载中…' : version.disk !== tab.base ? '磁盘已变化，请重新载入文件' : version.patch || '与磁盘相同')}</pre>
  </section>;
}
