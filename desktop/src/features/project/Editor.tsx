import { lazy, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import { Icon } from '../../components/icons';
import { basicSetup } from 'codemirror';
import { Compartment, EditorState, StateEffect } from '@codemirror/state';
import { Decoration, EditorView, highlightWhitespace, ViewPlugin, type DecorationSet, type ViewUpdate } from '@codemirror/view';
import { gotoLine, openSearchPanel, selectNextOccurrence } from '@codemirror/search';
import { copyLineDown, copyLineUp, moveLineDown, moveLineUp, selectAll, toggleLineComment } from '@codemirror/commands';
import { javascript } from '@codemirror/lang-javascript';
import { html } from '@codemirror/lang-html';
import { css } from '@codemirror/lang-css';
import { json, jsonParseLinter } from '@codemirror/lang-json';
import { completeAnyWord, startCompletion } from '@codemirror/autocomplete';
import { foldAll, HighlightStyle, indentRange, indentUnit, syntaxHighlighting, syntaxTree, unfoldAll } from '@codemirror/language';
import { tags } from '@lezer/highlight';
import { Dropdown } from '../../components/Dropdown';
import { lintGutter, linter, openLintPanel, type Diagnostic } from '@codemirror/lint';
import { FileHistory } from './FileHistory';
import { formatJson } from './format';
import { markdown } from '@codemirror/lang-markdown';
import { python } from '@codemirror/lang-python';
import { rust } from '@codemirror/lang-rust';
import { store } from '../../lib/store';
import { isConflict, reference, type Project, type Tab } from './model';
import { symbols, conflictBlocks } from './code';
import { sections, type Suggestion } from './assistant';
import { InlineReview, reviewField } from './review/Inline';

function language(path: string) {
  const name = path.split('/').pop()!.toLowerCase();
  const ext = name.split('.').pop()!;
  if (/^[cm]?[jt]sx?$/.test(ext)) return javascript({ typescript: ext.includes('ts'), jsx: ext.endsWith('x') });
  const languages = { html, htm: html, svg: html, vue: html, svelte: html, css, json, md: markdown, markdown, py: python, pyw: python, pyi: python, rs: rust };
  if (Object.hasOwn(languages, ext)) return languages[ext as keyof typeof languages]();
  const highlight = StateEffect.define<DecorationSet>();
  return ViewPlugin.fromClass(class {
    decorations = Decoration.none;
    timer?: ReturnType<typeof setTimeout>;
    closed = false;
    constructor(readonly view: EditorView) { this.schedule(0); }
    schedule(delay: number) {
      clearTimeout(this.timer);
      const doc = this.view.state.doc;
      if (doc.length > 128 * 1024) { this.decorations = Decoration.none; return; }
      this.timer = setTimeout(async () => {
        const { highlightCode } = await import('./highlight');
        if (this.closed || doc !== this.view.state.doc) return;
        this.view.dispatch({ effects: highlight.of(highlightCode(name, doc.toString())) });
      }, delay);
    }
    update(update: ViewUpdate) {
      if (update.docChanged) {
        this.decorations = this.decorations.map(update.changes);
        this.schedule(140);
      }
      for (const transaction of update.transactions) {
        for (const effect of transaction.effects) if (effect.is(highlight)) this.decorations = effect.value;
      }
    }
    destroy() { this.closed = true; clearTimeout(this.timer); }
  }, { decorations: plugin => plugin.decorations });
}

const states = new WeakMap<Tab, { state: EditorState; top: number }>();
const Preview = lazy(() => import('./Preview'));
const options = new Compartment();
const markers = new Compartment();
const colors = syntaxHighlighting(HighlightStyle.define([
  { tag: [tags.keyword, tags.modifier, tags.self, tags.operatorKeyword], class: 'syntax-keyword' },
  { tag: [tags.string, tags.regexp, tags.attributeValue, tags.url], class: 'syntax-string' },
  { tag: [tags.number, tags.bool, tags.null, tags.constant(tags.variableName)], class: 'syntax-number' },
  { tag: [tags.typeName, tags.className, tags.namespace, tags.tagName], class: 'syntax-type' },
  { tag: [tags.propertyName, tags.attributeName, tags.variableName], class: 'syntax-name' },
  { tag: [tags.function(tags.variableName), tags.function(tags.propertyName), tags.heading], class: 'syntax-function' },
  { tag: [tags.operator, tags.escape, tags.link], class: 'syntax-operator' },
  { tag: [tags.bracket, tags.separator], class: 'syntax-punctuation' },
  { tag: tags.comment, class: 'syntax-comment' },
  { tag: tags.invalid, class: 'syntax-invalid' },
]));

function preferences({ wrap, spaces, indent }: Project['preferences']) {
  return [EditorState.tabSize.of(indent), indentUnit.of(' '.repeat(indent)), wrap ? EditorView.lineWrapping : [], spaces ? highlightWhitespace() : []];
}

function position(state: EditorState) {
  const range = state.selection.main;
  const line = state.doc.lineAt(range.head);
  const size = state.selection.ranges.reduce((sum, item) => sum + item.to - item.from, 0);
  return `行 ${line.number}，列 ${range.head - line.from + 1}${size ? ` · 选中 ${size}` : ''}${state.selection.ranges.length > 1 ? ` · ${state.selection.ranges.length} 个光标` : ''}`;
}

function diagnostics(project: Project, tab: Tab) {
  const parse = jsonParseLinter();
  return [lintGutter(), linter(async view => {
    const doc = view.state.doc;
    const report = (items: readonly Diagnostic[]) => {
      if (view.state.doc !== doc || !view.dom.isConnected) return [];
      project.diagnostics.set(tab, items.slice(0, 30).map(item => ({ path: tab.path, line: doc.lineAt(item.from).number, message: item.message })));
      project.update();
      return items;
    };
    if (doc.length > 256 * 1024) return report([]);
    if (/\.json$/i.test(tab.path)) return report(await parse(view));
    const errors: Diagnostic[] = [];
    syntaxTree(view.state).iterate({ enter(node) {
      if (errors.length >= 30) return false;
      if (node.type.isError) errors.push({ from: node.from, to: node.to, severity: 'error', message: '语法异常，请检查附近的代码' });
    } });
    return report(errors);
  })];
}

function Proposal({ suggestion, blocked, apply, dismiss }: { suggestion: Suggestion; blocked: boolean; apply: (text: string) => void; dismiss: () => void }) {
  const [skip, remember] = useState<number[]>(suggestion.skipped ?? []);
  function setSkip(next: number[]) { suggestion.skipped = next; remember(next); }
  const { phase, selected, result } = suggestion;
  const parts = useMemo(() => result === undefined ? [] : sections(selected, result), [selected, result]);
  const labels = { draft: '补充要求后在聊天中发送', waiting: '等待回复', streaming: '生成中 · 暂不可应用', invalid: '回复不完整或格式不符，请重新选择代码', done: '选区建议 · 未写入磁盘' };
  return <section className="project-proposal">
    <div className="project-tools"><span>{labels[phase]}</span>
      {phase === 'done' && <button disabled={blocked || !parts.some((part,index) => part.before !== part.after && !skip.includes(index))}
        onClick={() => apply(parts.map((part,index) => skip.includes(index) ? part.before : part.after).join(''))}>应用到草稿</button>}
      <button onClick={dismiss}>关闭建议</button>
    </div>
    {blocked && <p>文件已变化或正在操作，暂不能应用。</p>}
    {phase === 'done' && result === selected && <p>选区没有变化</p>}
    {parts.map((part,index) => part.before !== part.after && <div key={index}>
      {phase === 'done' && <label><input type="checkbox" checked={!skip.includes(index)} onChange={event => setSkip(event.target.checked ? skip.filter(value => value !== index) : [...skip,index])} /> 采用此段 · 选区第 {1 + parts.slice(0,index).reduce((total, entry) => total + entry.before.split('\n').length - 1, 0)} 行</label>}
      {part.before && <pre className="removed">− {part.before}</pre>}{part.after && <pre className="added">+ {part.after}</pre>}
    </div>)}
  </section>;
}

const grammar = new Compartment();
const modes = ['ts','tsx','js','jsx','html','css','json','json5','md','py','rs','go','java','c','cpp','cs','sh','sql','toml','yaml','php','rb','swift','xml','txt'];

export default function Editor({ project, tab, save, saveAll, compare, reload, jump, footer, split, secondary, previewSide }: {
  footer: HTMLDivElement | null; split?: () => void; secondary: boolean; previewSide?: () => void;
  jump?: { line: number; column?: number; length?: number };
  project: Project; tab: Tab; save: () => void; saveAll: () => void; compare: () => void; reload: () => void;
}) {
  const parent = useRef<HTMLDivElement>(null);
  const editor = useRef<EditorView | null>(null);
  const mirrored = useRef('');
  const status = useRef<HTMLButtonElement>(null);
  const popup = useRef<HTMLDivElement>(null);
  const [menu, showMenu] = useState<{ left?: number; top?: number }>();
  const [filter, setFilter] = useState<string>();
  const prefs = project.preferences;
  function zoom(step: number) { project.configure({ font: step ? Math.min(26, Math.max(10, prefs.font + step)) : 13 }); }
  useEffect(() => {
    if (!menu) return;
    function dismiss(event: Event) { if (!popup.current?.contains(event.target as Node)) showMenu(undefined); }
    function escape(event: KeyboardEvent) { if (event.key === 'Escape') { showMenu(undefined); editor.current?.focus(); } }
    document.addEventListener('pointerdown', dismiss);
    document.addEventListener('keydown', escape);
    return () => { document.removeEventListener('pointerdown', dismiss); document.removeEventListener('keydown', escape); };
  }, [menu]);
  const mixed = /\r(?!\n)/.test(tab.base) || (tab.base.includes('\r\n') && /(^|[^\r])\n/.test(tab.base));
  const editable = project.info.trusted && !mixed;
  const selected = menu && editor.current?.state.selection.ranges.some(range => !range.empty);
  async function clipboard(action: '复制' | '剪切' | '粘贴') {
    const view = editor.current;
    if (!view) return;
    const state = view.state;
    const mutate = action !== '复制';
    if (mutate && (!editable || state.readOnly)) return;
    try {
      let text = '';
      if (action === '粘贴') {
        text = await navigator.clipboard.readText();
        if (!text) return;
      } else {
        const content = state.selection.ranges.filter(range => !range.empty).map(range => state.sliceDoc(range.from, range.to));
        if (!content.length) return;
        await navigator.clipboard.writeText(content.join(state.lineBreak));
      }
      if (view !== editor.current || !view.dom.isConnected) return;
      if (mutate) {
        if (!project.info.trusted || view.state.readOnly || view.state.doc !== state.doc || !view.state.selection.eq(state.selection)) {
          return store.toast('文档或选区已变化，请重新操作');
        }
        view.dispatch({...view.state.replaceSelection(text.replace(/\r\n?|\n/g, state.lineBreak)), userEvent: action === '剪切' ? 'delete.cut' : 'input.paste', scrollIntoView:true});
      }
      view.focus();
    } catch { store.toast(`${action}失败，请检查剪贴板权限或使用键盘快捷键`); }
  }
  const conflicted = isConflict(project.codes.get(tab.path));
  const blocks = useMemo(() => conflicted ? conflictBlocks(tab.text) : [], [conflicted, tab.text]);
  const block = blocks[0];
  const outline = useMemo(() => tab.text.length <= 256 * 1024 ? symbols(tab.text) : [], [tab.text]);
  const history = project.historyPath === tab.path;
  function browse(active: boolean) { project.historyPath = active ? tab.path : ''; project.update(); }
  const [floating, float] = useState<{left:number;top:number}>();
  const [currentLine, lineAt] = useState(1);
  const [mode, changeMode] = useState(tab.language ?? 'auto');
  const syntaxPath = mode === 'auto' ? tab.path : `file.${mode}`;
  const symbol = outline.filter(item => item.line <= currentLine).at(-1);
  const canPreview = /\.(md|markdown|html?|svg)$/i.test(tab.path);
  useLayoutEffect(() => {
    const view = editor.current;
    if (view && status.current) status.current.textContent = position(view.state);
  }, [footer, tab]);
  const code = /\.(?:[cm]?[jt]sx?|html?|css|json|rs|py)$/i.test(tab.path);
  const [rendered, toggle] = useState<{ jump: typeof jump; runningTab?: Tab }>();
  const preview = !!rendered && rendered.jump === jump;
  useLayoutEffect(() => {
    if (tab.media || preview) return;
    const previous = states.get(tab);
    let cursorTimer: ReturnType<typeof setTimeout>;
    const state = previous?.state ?? EditorState.create({ doc: tab.text, extensions: [
      EditorState.lineSeparator.of(tab.text.includes('\r\n') ? '\r\n' : '\n'),
      EditorState.readOnly.of(!editable), EditorView.editable.of(editable), basicSetup, grammar.of(language(syntaxPath)), colors,
      options.of(preferences(project.preferences)), markers.of([]), reviewField,
      editable ? EditorState.languageData.of(() => [{ autocomplete: completeAnyWord }]) : [],
      code ? diagnostics(project, tab) : [],
    ] });
    const view = new EditorView({ parent: parent.current!, state, dispatchTransactions(transactions, target) {
      target.update(transactions);
      if (transactions.some(change => change.selection || change.docChanged)) {
        clearTimeout(cursorTimer);
        cursorTimer = setTimeout(() => project.rememberCursor(tab, target.state.selection.main.head), 450);
        if (status.current) status.current.textContent = position(target.state);
        lineAt(target.state.doc.lineAt(target.state.selection.main.head).number);
        schedule();
      }
      if (transactions.some(change => change.docChanged)) {
        project.diagnostics.delete(tab);
        tab.text = mirrored.current = target.state.sliceDoc();
        project.update();
      }
    } });
    let timer: ReturnType<typeof setTimeout>;
    if (previous) view.scrollDOM.scrollTop = previous.top;
    else if (tab.cursor) view.dispatch({ selection: { anchor: Math.min(tab.cursor, state.doc.length) }, scrollIntoView: true });
    function hide() { clearTimeout(timer); float(undefined); }
    function schedule() {
      hide();
      timer = setTimeout(() => {
        const range = view.state.selection.main;
        if (!view.hasFocus || range.empty || view.state.selection.ranges.length !== 1 || !parent.current) return;
        const pos = view.coordsAtPos(range.head);
        const rect = parent.current.getBoundingClientRect();
        if (!pos || pos.top < rect.top || pos.bottom > rect.bottom) return;
        float({left: Math.max(4, Math.min(rect.width - 256, pos.left - rect.left)), top: pos.top - rect.top > 44 ? pos.top - rect.top - 41 : pos.bottom - rect.top + 6});
      }, 200);
    }
    function escape(event: KeyboardEvent) { if (event.key === 'Escape') hide(); }
    view.scrollDOM.addEventListener('scroll', hide);
    view.contentDOM.addEventListener('blur', hide);
    view.contentDOM.addEventListener('keydown', escape);
    view.contentDOM.addEventListener('pointerup', schedule);
    window.addEventListener('resize', hide);
    editor.current = view;
    mirrored.current = view.state.sliceDoc();
    if (status.current) status.current.textContent = position(view.state);
    return () => {
      clearTimeout(timer);
      window.removeEventListener('resize', hide);
      view.scrollDOM.removeEventListener('scroll', hide);
      view.contentDOM.removeEventListener('blur', hide);
      view.contentDOM.removeEventListener('keydown', escape);
      view.contentDOM.removeEventListener('pointerup', schedule);
      states.set(tab, { state: view.state, top: view.scrollDOM.scrollTop });
      clearTimeout(cursorTimer);
      project.rememberCursor(tab, view.state.selection.main.head);
      view.destroy();
      editor.current = null;
    };
  }, [tab, project, editable, preview, code]);
  useLayoutEffect(() => {
    const view = editor.current;
    if (view && mirrored.current !== tab.text) view.dispatch({ changes: { from: 0, to: view.state.doc.length, insert: tab.text }, userEvent: 'input.apply' });
  }, [tab, tab.text, preview]);
  useLayoutEffect(() => {
    editor.current?.dispatch({ effects: options.reconfigure(preferences(prefs)) });
    editor.current?.requestMeasure();
  }, [tab, prefs, preview]);
  useEffect(() => {
    const view = editor.current;
    if (!view) return;
    const timer = setTimeout(() => {
      const lines = new Set<number>();
      if (tab.text !== tab.base && Math.max(tab.text.length, tab.base.length) <= 128 * 1024) {
        let line = 1;
        for (const part of sections(tab.base, tab.text)) {
          const count = part.after.split('\n').length - 1;
          if (part.before !== part.after) {
            const last = line + Math.max(0, count - Number(part.after.endsWith('\n')));
            for (let number = line; number <= last && lines.size < 1000; number++) lines.add(Math.min(number, view.state.doc.lines));
          }
          line += count;
        }
      }
      const mark = Decoration.line({ class: 'cm-draft-line' });
      const decorations = Decoration.set([...lines].map(number => mark.range(view.state.doc.line(number).from)));
      view.dispatch({ effects: markers.reconfigure(EditorView.decorations.of(decorations)) });
    }, 220);
    return () => clearTimeout(timer);
  }, [tab, tab.base, tab.text, preview]);
  useLayoutEffect(() => {
    if (!jump) return;
    const view = editor.current;
    if (!view) return;
    const line = view.state.doc.line(Math.min(jump.line, view.state.doc.lines));
    const anchor = jump.column ? Math.min(line.to, line.from + jump.column - 1) : line.from;
    const head = jump.column ? Math.min(line.to, anchor + (jump.length ?? 0)) : line.to;
    view.dispatch({ selection: { anchor, head }, effects: EditorView.scrollIntoView(anchor, { y: 'center' }) });
    if (jump.length !== undefined) view.focus();
  }, [jump]);
  function insert() {
    const state = editor.current!.state;
    const range = state.selection.main;
    try {
      project.quote(tab.path, range.empty ? 1 : state.doc.lineAt(range.from).number,
        range.empty ? tab.text : state.sliceDoc(range.from, range.to));
      float(undefined);
    } catch (error) { store.toast(String(error)); }
  }
  const suggestion = project.suggestion?.tab === tab ? project.suggestion : undefined;
  function ask(action: string) {
    const state = editor.current!.state;
    const range = state.selection.main;
    if (!project.insert) return store.toast('请先打开聊天输入框');
    if (range.empty || state.selection.ranges.length !== 1) return store.toast('请先选择一段连续代码');
    try {
      const selected = state.sliceDoc(range.from, range.to);
      const snippet = reference(tab.path, state.doc.lineAt(range.from).number, selected);
      if (action === '解释') return project.insert(`请解释以下选区的行为与注意事项，不要调用工具。\n${snippet}`);
      if (project.suggestion) return store.toast(`请先关闭 ${project.suggestion.path} 的建议`);
      const tag = `bc-${crypto.randomUUID()}`;
      project.insert(`请${action}以下选区，不调用工具，不写文件。仅返回一个代码块，首行是 \`\`\`${tag}，末行是 \`\`\`，中间是完整替换内容，保留缩进。\n${snippet}\n要求：`);
      project.suggestion = { tab, path: tab.path, tag, original: tab.text, selected: selected.replace(/\r\n/g, '\n'), from: range.from, to: range.to, phase: 'draft' };
      project.update();
    } catch (reason) { store.toast(String(reason)); }
  }
  function blocked() {
    return !editable || !suggestion || project.suggestion !== suggestion || tab.text !== suggestion.original || !!tab.saving || !!tab.conflict || project.running || project.busy;
  }
  function dismiss() { if (project.suggestion === suggestion) { project.suggestion = undefined; project.update(); } }
  function apply(text: string) {
    const view = editor.current;
    if (!view || blocked() || suggestion?.phase !== 'done') return;
    const { from, to } = suggestion;
    const insert = text.replace(/\n/g, view.state.lineBreak);
    const next = view.state.sliceDoc(0, from) + insert + view.state.sliceDoc(to);
    if (new TextEncoder().encode(next).length > 1024 * 1024) return store.toast('内容超过 1 MiB');
    view.dispatch({ changes: { from, to, insert }, userEvent: 'input.apply' });
    dismiss(); view.focus();
  }
  function replace(view: EditorView, text: string) {
    const insert = text.replace(/\r\n|\r|\n/g, view.state.lineBreak);
    if (new TextEncoder().encode(insert).length > 1024 * 1024) return store.toast('内容超过 1 MiB');
    view.dispatch({ changes: { from: 0, to: view.state.doc.length, insert }, userEvent: 'input' });
    view.focus();
  }
  async function restore(text: string) {
    const view = editor.current, before = tab.text;
    if (!view || !editable) return;
    if (before !== tab.base && !await store.confirmDialog({ title: '替换未保存的草稿？', body: '历史版本会替换当前编辑内容，保存前不会修改磁盘。', confirmLabel: '替换草稿', danger: true })) return;
    if (view !== editor.current || tab.text !== before || tab.saving || tab.conflict || project.busy || project.running) return;
    replace(view, text); browse(false);
  }
  function format() {
    const view = editor.current!;
    if (view.state.doc.length > 256 * 1024) return store.toast('仅格式化 256 KiB 以内的代码');
    if (/\.json$/i.test(tab.path)) {
      try { replace(view, formatJson(tab.text)); } catch (reason) { store.toast(String(reason)); }
    } else {
      view.dispatch({ changes: indentRange(view.state, 0, view.state.doc.length), userEvent: 'input' });
      view.focus();
    }
  }
  function jumpTo(number: number) {
    const view = editor.current!;
    const line = view.state.doc.line(number);
    view.dispatch({ selection: { anchor: line.from, head: line.to }, effects: EditorView.scrollIntoView(line.from, { y: 'center' }) });
    setFilter(undefined); view.focus();
  }
  if (tab.media) return <Preview project={project} tab={tab} />;
  if (preview) return <><div className="project-tools"><button onClick={() => toggle(undefined)}>返回源码</button>
    <span>{rendered.runningTab ? '交互预览 · 重启以加载变更' : '静态预览 · 不执行脚本'}</span>
    {project.info.trusted && /\.html?$/i.test(tab.path) && <button onClick={() => toggle({ jump, runningTab: rendered.runningTab ? undefined : tab })}>{rendered.runningTab ? '停止运行' : '运行脚本'}</button>}
  </div><Preview key={String(!!rendered.runningTab)} project={project} tab={rendered.runningTab ?? tab} interactive={!!rendered.runningTab} /></>;
  return <>
    {tab.conflict && <p className="project-conflict" role="alert">磁盘内容已变化或文件不可读。当前内容已保留，请对比后重新载入。</p>}
    {conflicted && editable && (block ? <section className="project-merge">
      <div className="project-tools"><span>剩余 {blocks.length} 处冲突</span>
        {(['当前', '传入', '两者'] as const).map((label, index) => <button key={label} disabled={project.running || tab.saving || project.busy} onClick={() => {
          const value = [block.ours, block.theirs, block.ours + block.theirs][index];
          replace(editor.current!, tab.text.slice(0, block.from) + value + tab.text.slice(block.to));
        }}>保留{label}</button>)}
      </div>
      <div className="project-pair"><pre>当前版本{'\n'}{block.ours}</pre><pre>传入版本{'\n'}{block.theirs}</pre></div>
    </section> : <p className="project-conflict">请检查冲突内容，保存后到 Git 面板确认暂存。</p>)}
    <div className="project-tools project-editor-tools project-breadcrumb">
      <span title={tab.path}>{tab.path.split('/').join(' › ')}</span>
      {!!outline.length && <Dropdown label="跳转到符号" placeholder={symbol?.name || '符号'} choose={value => value === 'search' ? setFilter('') : jumpTo(Number(value))}
        items={[{ value: 'search', label: '搜索符号…' }, ...outline.map(item => ({ value: String(item.line), label: `${item.line} · ${item.name}` }))]} />}
      <i />
      {canPreview && <button title="预览" aria-label="预览" onClick={() => toggle({ jump })}><Icon name="i-eye" /></button>}
      {editable && tab.text !== tab.base && <button className="save" title="保存 ⌘S" aria-label="保存" disabled={tab.saving || project.busy || project.running} onClick={save}><Icon name="i-check" /></button>}
      {!editable && <small>{mixed ? '混合换行 · 只读' : '只读'}</small>}
      {split && !secondary && <button aria-label="分屏编辑" title="分屏编辑" onClick={split}><Icon name="i-sidebar" /></button>}
      <button title="更多编辑操作" aria-label="更多编辑操作" onClick={() => showMenu({})}><Icon name="i-more" /></button>
    </div>
    {suggestion && <Proposal key={suggestion.tag} suggestion={suggestion} blocked={blocked()} apply={apply} dismiss={dismiss} />}
    {history && <FileHistory project={project} tab={tab} load={restore} close={() => browse(false)} />}
    {filter !== undefined && <div className="project-symbols"><input autoFocus aria-label="文件内符号搜索" value={filter} placeholder="查找符号 · Esc 关闭" onChange={event => setFilter(event.target.value)} onKeyDown={event => {
      if (event.key === 'Escape') { setFilter(undefined); editor.current?.focus(); }
      if (event.key === 'Enter') { const match = outline.find(item => item.name.toLowerCase().includes(filter.toLowerCase())); if (match) jumpTo(match.line); }
    }} /><button onClick={() => setFilter(undefined)}>关闭</button>
      {outline.filter(item => item.name.toLowerCase().includes(filter.toLowerCase())).map(item => <button key={item.line} onClick={() => jumpTo(item.line)}>{item.line} · {item.name}</button>)}</div>}
    {menu && <div className="editor-popup" ref={popup} style={menu} role="group" aria-label="编辑器操作" onMouseDown={event => event.preventDefault()} onClick={event => { if ((event.target as Element).closest('button')) showMenu(undefined); }}>
      <button disabled={!selected} onClick={() => void clipboard('复制')}>复制<kbd aria-hidden="true">⌘C</kbd></button>
      {editable && <button disabled={!selected} onClick={() => void clipboard('剪切')}>剪切<kbd aria-hidden="true">⌘X</kbd></button>}
      {editable && <button onClick={() => void clipboard('粘贴')}>粘贴<kbd aria-hidden="true">⌘V</kbd></button>}
      <button onClick={() => { selectAll(editor.current!); editor.current!.focus(); }}>全选<kbd aria-hidden="true">⌘A</kbd></button>
      <hr />
      {canPreview && previewSide && <button onClick={previewSide}>在右侧预览</button>}
      <button onClick={insert}>引用代码</button>
      <button onClick={() => openSearchPanel(editor.current!)}>查找与替换 ⌘F</button>
      {editable && project.status && <button aria-pressed={history} onClick={() => browse(!history)}>文件历史</button>}
      {editable && <button onClick={() => ask('重构')}>AI 重构选区</button>}
      <button onClick={() => ask('解释')}>AI 解释选区</button>
      {editable && <button onClick={() => ask('修改')}>AI 修改选区</button>}
      <button onClick={() => gotoLine(editor.current!)}>跳行 ⌘L</button>
      <button onClick={() => setFilter('')}>搜索符号 ⌘⇧O</button>
      <button onClick={compare}>对比磁盘</button><button disabled={tab.saving || project.busy} onClick={reload}>重新载入</button>
      {editable && <button onClick={() => { editor.current!.focus(); startCompletion(editor.current!); }}>补全</button>}
      {code && <button onClick={() => openLintPanel(editor.current!)}>诊断</button>}
      {editable && code && !/\.py$/i.test(tab.path) && <button onClick={format}>{/\.json$/i.test(tab.path) ? '格式化 JSON' : '整理缩进'}</button>}
      <button onClick={() => foldAll(editor.current!)}>全部折叠</button><button onClick={() => unfoldAll(editor.current!)}>全部展开</button>
      <button aria-pressed={prefs.wrap} onClick={() => project.configure({ wrap: !prefs.wrap })}>自动换行</button>
      <button aria-pressed={prefs.spaces} onClick={() => project.configure({ spaces: !prefs.spaces })}>显示空白字符</button>
      <div><button onClick={() => zoom(-1)}>A−</button><button onClick={() => zoom(0)}>{prefs.font}px</button><button onClick={() => zoom(1)}>A＋</button></div>
    </div>}
    <InlineReview project={project} tab={tab} editor={editor} />
    <div className="project-editor" ref={parent} style={{ fontSize: prefs.font }} onContextMenu={event => {
      if (!(event.target as Element).closest('.cm-content,.cm-gutters')) return;
      event.preventDefault();
      const rect = event.currentTarget.parentElement!.getBoundingClientRect();
      showMenu({ left: Math.max(0, Math.min(rect.width - 188, event.clientX - rect.left)), top: Math.max(0, Math.min(rect.height - 360, event.clientY - rect.top)) });
    }} onKeyDownCapture={event => {
      if (event.nativeEvent.isComposing || !(event.target as Element).closest('.cm-content')) return;
      const key = event.key.toLowerCase();
      const mod = event.metaKey || event.ctrlKey;
      const view = editor.current!;
      if (mod && !event.altKey && ['=', '+', '-', '0'].includes(key)) {
        event.preventDefault(); event.stopPropagation(); zoom(key === '0' ? 0 : key === '-' ? -1 : 1); return;
      }
      if (mod && event.shiftKey && key === 'o') { event.preventDefault(); event.stopPropagation(); setFilter(''); return; }
      if (mod && !event.shiftKey && !event.altKey && (key === 'd' || key === '/')) {
        event.preventDefault(); event.stopPropagation();
        if (key === 'd') selectNextOccurrence(view); else if (editable) toggleLineComment(view);
        return;
      }
      if (editable && !mod && event.altKey && (key === 'arrowup' || key === 'arrowdown')) {
        event.preventDefault(); event.stopPropagation();
        const up = key === 'arrowup';
        (event.shiftKey ? up ? copyLineUp : copyLineDown : up ? moveLineUp : moveLineDown)(view); return;
      }
      if ((event.metaKey || event.ctrlKey) && !event.shiftKey && !event.altKey && ['l', 'f'].includes(event.key.toLowerCase())) {
        event.preventDefault(); event.stopPropagation();
        if (event.key.toLowerCase() === 'l') gotoLine(editor.current!); else openSearchPanel(editor.current!);
        return;
      }
      if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === 's') {
        event.preventDefault();
        event.stopPropagation();
        if (editable) { if (event.shiftKey) saveAll(); else save(); }
      }
    }}>
      {floating && <div role="toolbar" aria-label="AI 选区操作" className="selection-tools" style={floating} onMouseDown={event => event.preventDefault()} onClick={() => float(undefined)}>
        <button onClick={insert}><Icon name="i-spark" />添加到对话</button>
        {(editable ? ['解释','修改','重构'] : ['解释']).map(action => <button key={action} onClick={() => ask(action)}>{action}</button>)}
      </div>}
    </div>
    {footer && createPortal(<div className="editor-status"><button ref={status} title="跳转到行 ⌘L" onClick={() => gotoLine(editor.current!)} />
      <button title="切换缩进宽度" onClick={() => project.configure({ indent: prefs.indent === 2 ? 4 : 2 })}>空格 {prefs.indent}</button>
      <span>UTF-8 · {mixed ? '混合' : tab.base.includes('\r\n') ? 'CRLF' : 'LF'}</span>
      <Dropdown label="语法高亮" placeholder={tab.path.split('.').pop()!.toUpperCase()} value={mode === 'auto' ? undefined : mode}
        items={[{value:'auto', label:'自动识别'}, ...modes.map(value => ({ value, label:value.toUpperCase() }))]} choose={value => {
          tab.language = value; changeMode(value);
          editor.current?.dispatch({effects:grammar.reconfigure(language(value === 'auto' ? tab.path : `file.${value}`))});
        }} />
    </div>, footer)}
  </>;
}
