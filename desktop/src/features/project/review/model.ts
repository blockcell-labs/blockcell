import type { Project } from '../model';

export interface Block { line: number; added: number; removed: number; old?: string; new?: string }
const labels = {
  pending: '待审阅', committed: '已提交', rebased: '已保留其他修改', updated: '文件已更新',
  overlap: '修改内容重叠', missing: '已删除或移动', unavailable: '无法核验', unmerged: 'Git 合并冲突',
};
export interface ReviewFile {
  path: string; turn: string; version: string; created: boolean; conflict?: string; blocks: Block[];
  status?: keyof typeof labels;
}
export function reviewLabel(file: ReviewFile) {
  return file.status ? labels[file.status] : file.conflict ? '需确认' : '待审阅';
}
interface Result { done: string[]; removed: string[]; errors: string[]; undo: boolean }

export function stats(files: ReviewFile[]) {
  let added = 0, removed = 0;
  for (const file of files) for (const block of file.blocks) {
    added += block.added; removed += block.removed;
  }
  return `+${added} −${removed}`;
}

export class ReviewState {
  files = new Map<string, ReviewFile>();
  history = new Map<string, string>();
  error = '';
  private sequence = 0;
  private undoId = 0;
  private project: Project;
  constructor(project: Project) { this.project = project; }

  async load() {
    const project = this.project;
    if (!project.info.trusted || project.info.pluginOnly) return;
    const request = ++this.sequence;
    const paths = project.tabs.map(tab => tab.path);
    try {
      const entries = await project.call<ReviewFile[]>('review_list', '', { text: JSON.stringify(paths) });
      if (request !== this.sequence) return;
      const next = new Map<string, ReviewFile>();
      for (const entry of entries) {
        const old = this.files.get(entry.path);
        if (old && old.turn !== entry.turn) this.history.set(old.turn, '修改已合并至后续任务');
        if (entry.status === 'committed') {
          this.history.set(entry.turn, '已提交');
          continue;
        }
        const reuse = old?.version === entry.version && (!paths.includes(entry.path) || old.blocks[0]?.old !== undefined);
        next.set(entry.path, reuse ? old : entry);
      }
      this.files = next;
      this.error = '';
    } catch (reason) {
      if (request !== this.sequence) return;
      this.error = String(reason);
    }
    project.update();
  }

  async decide(files: ReviewFile[], accept: boolean, index?: number, undo?: number) {
    const project = this.project;
    if (project.busy || project.running || !project.info.trusted) throw Error('请等待项目任务结束');
    if (undo !== undefined && undo !== this.undoId) throw Error('撤销操作已过期');
    if (project.tabs.some(tab => (undo !== undefined || files.some(file => file.path === tab.path)) &&
        (tab.saving || tab.base !== tab.text))) throw Error('请先保存或关闭待处理文件的草稿');
    if (files.some(file => this.files.get(file.path)?.version !== file.version)) throw Error('修改已变化，请刷新后重试');
    const blocked = files.find(file => file.conflict);
    if (blocked && (!accept || files.length > 1)) throw Error(`${blocked.path}：${blocked.conflict}`);
    const id = ++this.undoId;
    project.busy = true;
    project.update();
    try {
      const payload = files.map(file => ({ path: file.path, version: file.version, accept, index }));
      const result = await project.call<Result>(undo === undefined ? 'review_decide' : 'review_undo', '', { text: JSON.stringify(payload) });
      for (const path of result.removed) {
        project.tabs = project.tabs.filter(tab => tab.path !== path || tab.text !== tab.base);
        project.pinned.delete(path);
        if (project.active === path) project.active = project.tabs.at(-1)?.path ?? '';
        if (project.split === path) project.split = '';
      }
      if (result.removed.length) project.rememberLayout();
      for (const file of files) if (result.done.includes(file.path)) {
        const action = accept ? '接受' : '拒绝';
        const previous = this.history.get(file.turn);
        this.history.set(file.turn, previous && !previous.includes(action) ? '已完成修改审阅' : `已${action}修改`);
      }
      return { ...result, id };
    } finally {
      try { await project.synchronize(); }
      finally { project.busy = false; project.update(); }
    }
  }
}
