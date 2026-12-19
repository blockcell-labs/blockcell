import { useImperativeHandle, useLayoutEffect, useRef, type Ref } from 'react';
import { Compartment, EditorState, StateEffect } from '@codemirror/state';
import { Decoration, EditorView, keymap, placeholder, ViewPlugin, WidgetType, type ViewUpdate } from '@codemirror/view';
import { cursorCharLeft, cursorCharRight, deleteCharBackward, deleteCharForward, history, historyKeymap, insertNewline, isolateHistory } from '@codemirror/commands';
import { colors, memberHint, teamMentions, type Member } from '../lib/team';

export interface ComposerInput {
  focus(): void;
  readonly selectionStart: number;
  replace(from: number, to: number, text: string): void;
}

interface Props {
  ref: Ref<ComposerInput>;
  value: string;
  roles: Member[];
  placeholder: string;
  readOnly: boolean;
  change(text: string, caret: number | null): void;
  keyDown(event: KeyboardEvent): void;
  replaceMember(from: number, to: number): void;
  files(files: FileList): void;
  closeMenu(): void;
}

class MemberTag extends WidgetType {
  constructor(readonly role: Member, readonly label: string) { super(); }
  eq(other: MemberTag) { return this.role === other.role && this.label === other.label; }
  toDOM() {
    const tag = document.createElement('span');
    tag.className = 'team-chip';
    tag.style.color = colors[this.role.color];
    tag.title = `${memberHint(this.role)} · 点击替换`;
    const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
    svg.setAttribute('class', 'ico');
    svg.setAttribute('aria-hidden', 'true');
    const use = document.createElementNS(svg.namespaceURI, 'use');
    use.setAttribute('href', `#${this.role.icon}`);
    svg.append(use);
    tag.append(svg, this.label);
    return tag;
  }
  ignoreEvent() { return false; }
}

const compositionFinished = StateEffect.define<null>();

function memberTags(roles: Member[]) {
  function decorate(view: EditorView) {
    const text = view.state.doc.toString();
    return Decoration.set(teamMentions(text, roles).map(({from,to,role}) =>
      Decoration.replace({widget:new MemberTag(role, text.slice(from,to))}).range(from,to)));
  }
  return ViewPlugin.fromClass(class {
    decorations;
    constructor(view: EditorView) { this.decorations = decorate(view); }
    update(update: ViewUpdate) {
      if (update.view.compositionStarted) this.decorations = this.decorations.map(update.changes);
      else if (update.docChanged || update.transactions.some(transaction => transaction.effects.some(effect => effect.is(compositionFinished)))) {
        this.decorations = decorate(update.view);
      }
    }
  }, {
    decorations: plugin => plugin.decorations,
    provide: plugin => EditorView.atomicRanges.of(view => view.plugin(plugin)?.decorations ?? Decoration.none),
  });
}

export function ComposerEditor(props: Props) {
  const host = useRef<HTMLDivElement>(null);
  const editor = useRef<EditorView | null>(null);
  const latest = useRef(props);
  latest.current = props;
  const options = useRef(new Compartment()).current;
  const undo = useRef(new Compartment()).current;
  useImperativeHandle(props.ref, () => ({
    focus() { editor.current?.focus(); },
    get selectionStart() { return editor.current?.state.selection.main.from ?? 0; },
    replace(from,to,insert) {
      const view = editor.current;
      if (!view || view.state.readOnly) return;
      view.dispatch({changes:{from,to,insert}, selection:{anchor:from + insert.length}, scrollIntoView:true,
        annotations:isolateHistory.of('full'), userEvent:'input.complete'});
      view.focus();
    },
  }), []);
  useLayoutEffect(() => {
    function notify(view: EditorView) {
      const range = view.state.selection.main;
      latest.current.change(view.state.doc.toString(), range.empty && !view.compositionStarted ? range.head : null);
    }
    const view = new EditorView({parent:host.current!, doc:latest.current.value, extensions:[
      options.of([]), EditorView.lineWrapping, undo.of(history()),
      EditorView.contentAttributes.of({'aria-label':'消息输入框', 'aria-multiline':'true'}),
      EditorView.domEventHandlers({
        keydown(event) {
          if (event.isComposing || event.keyCode === 229) return event.key === 'Enter';
          latest.current.keyDown(event);
          return event.defaultPrevented;
        },
        mousedown(event,view) {
          const tag = (event.target as Element).closest('.team-chip');
          if (!tag || event.button !== 0 || view.state.readOnly) return false;
          const from = view.posAtDOM(tag);
          view.focus();
          latest.current.replaceMember(from, from + (tag.textContent?.length ?? 0));
          return true;
        },
        paste(event) {
          if (!event.clipboardData?.files.length) return false;
          latest.current.files(event.clipboardData.files);
          return true;
        },
        drop(event) { return !!event.dataTransfer?.files.length; },
        blur() { latest.current.closeMenu(); },
        compositionend() {
          queueMicrotask(() => {
            if (editor.current !== view) return;
            view.dispatch({effects:compositionFinished.of(null)});
            notify(view);
          });
        },
      }),
      keymap.of([...historyKeymap, {key:'Enter',run:insertNewline,shift:insertNewline},
        {key:'ArrowLeft',run:cursorCharLeft}, {key:'ArrowRight',run:cursorCharRight},
        {key:'Backspace',run:deleteCharBackward}, {key:'Delete',run:deleteCharForward}]),
      EditorView.updateListener.of(update => {
        if (update.docChanged || update.selectionSet) notify(update.view);
      }),
    ]});
    editor.current = view;
    return () => { editor.current = null; view.destroy(); };
  }, [options,undo]);
  useLayoutEffect(() => {
    editor.current?.dispatch({effects:options.reconfigure([memberTags(props.roles), placeholder(props.placeholder),
      EditorState.readOnly.of(props.readOnly), EditorView.editable.of(!props.readOnly)])});
  }, [options,props.roles,props.placeholder,props.readOnly]);
  useLayoutEffect(() => {
    const view = editor.current;
    if (!view || props.value === view.state.doc.toString()) return;
    view.dispatch({changes:{from:0,to:view.state.doc.length,insert:props.value},selection:{anchor:props.value.length},scrollIntoView:true,
      effects:props.value ? [] : undo.reconfigure([])});
    if (!props.value) view.dispatch({effects:undo.reconfigure(history())});
  }, [props.value,undo]);
  return <div className="composer-editor" ref={host} />;
}
