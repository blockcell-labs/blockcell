import { useEffect, useLayoutEffect, type RefObject } from 'react';
import { StateEffect, StateField, type Range } from '@codemirror/state';
import { Decoration, EditorView, WidgetType, type DecorationSet } from '@codemirror/view';
import { changedText, type Project, type Tab } from '../model';
import { Decisions, resolveReview } from './Review';
import { stats, type ReviewFile } from './model';

const highlight = StateEffect.define<DecorationSet>();
export const reviewField = StateField.define<DecorationSet>({
  create: () => Decoration.none,
  update(value, transaction) {
    if (transaction.docChanged) return Decoration.none;
    return transaction.effects.find(effect => effect.is(highlight))?.value ?? value;
  },
  provide: field => EditorView.decorations.from(field),
});

class Controls extends WidgetType {
  constructor(readonly project: Project, readonly file: ReviewFile, readonly index: number, readonly locked: boolean) { super(); }
  toDOM() {
    const row = document.createElement('div');
    row.className = 'review-widget';
    const bar = document.createElement('div');
    for (const accept of [true, false]) {
      const button = document.createElement('button');
      const label = document.createElement('span');
      label.textContent = accept ? '接受' : '拒绝';
      button.className = accept ? 'review-accept' : 'review-reject';
      button.append(accept ? '✓' : '✕', label);
      button.setAttribute('aria-label', `${label.textContent}此处修改`);
      button.dataset.tip = accept ? '接受此处修改 · ⌘↵' : '拒绝此处修改 · ⌘⌫';
      button.disabled = this.locked;
      button.onmousedown = event => event.preventDefault();
      button.onclick = () => void resolveReview(this.project, [this.file], accept, this.index);
      bar.append(button);
    }
    const position = document.createElement('small');
    position.textContent = `${this.index + 1} / ${this.file.blocks.length}`;
    bar.append(position);
    row.append(bar);
    const block = this.file.blocks[this.index];
    if (block.old) {
      const removed = document.createElement('pre');
      const old = block.old.replace(/\r?\n$/, '');
      if (block.removed === 1 && block.added === 1 && old.length < 8192) {
        const [prefix, middle, suffix] = changedText(old, block.new!.replace(/\r?\n$/, ''));
        const mark = document.createElement('mark');
        mark.textContent = middle;
        removed.append(prefix, mark, suffix);
      } else removed.textContent = old || ' ';
      row.append(removed);
    }
    return row;
  }
}

function decorations(view: EditorView, project: Project, file: ReviewFile, locked: boolean) {
  const ranges: Range<Decoration>[] = [];
  const doc = view.state.doc;
  for (const [index, block] of file.blocks.entries()) {
    const tail = block.line > doc.lines;
    const from = tail ? doc.length : doc.line(block.line).from;
    ranges.push(Decoration.widget({ widget: new Controls(project, file, index, locked), block: true, side: tail ? 1 : -1 }).range(from));
    for (let offset = 0; offset < block.added && block.line + offset <= doc.lines && ranges.length < 12000; offset++) {
      const line = doc.line(block.line + offset);
      ranges.push(Decoration.line({ class: 'review-added' }).range(line.from));
      if (block.removed === 1 && block.added === 1 && line.length < 8192) {
        const [prefix, middle] = changedText(line.text, block.old!.replace(/\r?\n$/, ''));
        if (middle) ranges.push(Decoration.mark({ class: 'review-word' }).range(line.from + prefix.length, line.from + prefix.length + middle.length));
      }
    }
  }
  return Decoration.set(ranges, true);
}

export function InlineReview({ project, tab, editor }: { project: Project; tab: Tab; editor: RefObject<EditorView | null> }) {
  const file = project.review.files.get(tab.path);
  const missing = file?.blocks[0]?.old === undefined;
  const draft = tab.base !== tab.text || !!tab.saving;
  const locked = draft || project.busy || project.running;
  const warning = file?.conflict || (tab.conflict ? '磁盘已更新' : draft ? '请先保存草稿' : '');
  useEffect(() => {
    if (file && missing && !file.conflict && file.blocks.length) void project.review.load();
  }, [file, missing, project]);
  useEffect(() => {
    const scroll = editor.current?.scrollDOM;
    const gutter = scroll?.querySelector<HTMLElement>('.cm-gutters');
    if (!file || !scroll || !gutter) return;
    const measure = () => scroll.style.setProperty('--review-gutter', `${gutter.offsetWidth}px`);
    const observer = new ResizeObserver(measure);
    measure();
    observer.observe(gutter);
    return () => {
      observer.disconnect();
      scroll.style.removeProperty('--review-gutter');
    };
  }, [editor, file, tab]);
  useEffect(() => {
    const view = editor.current;
    if (!view) return;
    const visible = file && !warning && !missing && !project.running;
    view.dispatch({ effects: highlight.of(visible ? decorations(view, project, file, locked) : Decoration.none) });
    if (!visible || locked) return;
    function shortcut(event: KeyboardEvent) {
      if (!file || !view || event.isComposing || event.shiftKey || event.defaultPrevented) return;
      const selection = view.state.selection.main;
      const line = view.state.doc.lineAt(selection.head).number;
      const index = file.blocks.findIndex(block => line >= Math.min(block.line, view.state.doc.lines) && line < block.line + Math.max(1, block.added));
      if (event.altKey && !event.metaKey && !event.ctrlKey && ['ArrowDown', 'ArrowUp'].includes(event.key)) {
        move(event.key === 'ArrowDown' ? 1 : -1);
      } else if (index >= 0 && selection.empty && (event.metaKey || event.ctrlKey) && !event.altKey && ['Enter', 'Backspace'].includes(event.key)) {
        void resolveReview(project, [file], event.key === 'Enter', index);
      } else return;
      event.preventDefault(); event.stopPropagation();
    }
    view.contentDOM.addEventListener('keydown', shortcut, true);
    return () => view.contentDOM.removeEventListener('keydown', shortcut, true);
  }, [file, warning, missing, locked, project, tab, editor, project.running]);
  useLayoutEffect(() => () => {
    const view = editor.current;
    if (view) view.dispatch({ effects: highlight.of(Decoration.none) });
  }, [editor]);
  function move(direction: number) {
    const view = editor.current;
    if (!file || !view) return;
    const doc = view.state.doc;
    const line = doc.lineAt(view.state.selection.main.head).number;
    const lines = file.blocks.map(block => Math.min(block.line, doc.lines));
    if (direction < 0) lines.reverse();
    const target = lines.find(number => (number - line) * direction > 0) ?? lines[0];
    const anchor = doc.line(target).from;
    view.dispatch({ selection: { anchor }, effects: EditorView.scrollIntoView(anchor, { y: 'center' }) });
    view.focus();
  }
  if (!file) return null;
  return <div className="project-tools review-toolbar">
    <span title={warning || `当前文件待审阅修改 · ${stats([file])}`}>{warning || <>{file.blocks.length}<span className="review-unit"> 处修改</span><span className="review-stats"> · {stats([file])}</span></>}</span>
    {!warning && file.blocks.length > 1 && <>
      <button title="上一处修改 · ⌥↑" onClick={() => move(-1)}>↑</button>
      <button title="下一处修改 · ⌥↓" onClick={() => move(1)}>↓</button>
    </>}
    <Decisions project={project} files={[file]} scope="当前文件" disabled={locked} />
  </div>;
}
