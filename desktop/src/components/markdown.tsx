import { createContext, useContext, useMemo, useState, type ReactNode } from 'react';
import { projectLocation } from '../lib/chat-output';
import { artifactPath, type Artifact } from '../lib/artifacts';
import { copyText } from '../lib/clipboard';
import { finder, workspaceFile } from '../lib/native-files';
import { isTauri } from '../lib/tauri';
import { pathAction } from '../features/project/Workbench';
import { MessageComposer } from './composer';
import { ContextTarget } from './context-menu';
import { store } from '../lib/store';
import { CopyButton } from './CopyButton';
import { Diagram } from './diagram';
import { ChatCardView } from './chat-card';
import { cardBlocks, cardText } from '../lib/chat-ui';
import { usePreviewSelection } from './preview-selection';

export const ArtifactLinks = createContext<Artifact[]>([]);
export const CitationLinks = createContext<ReadonlyMap<number,()=>void> | undefined>(undefined);
const Passive = createContext(false);
const ProjectRoot = createContext<string | undefined>(undefined);

function FileReference({text, children, preview}: {text:string; children:ReactNode; preview?: () => void}) {
  const root = useContext(ProjectRoot);
  const location = root && projectLocation(text);
  if (!location) return preview ? <button className="local-link" onClick={preview}>{children}</button> : children;
  const reference = text.includes('/') ? 'path' : 'name';
  const open = () => {
    const project = store.output.project;
    if (!project || project.root !== root) return;
    project.locationRequest = { ...location, reference, preview: /\.svg$/i.test(text) };
    store.setInspTab('project');
    project.update();
  };
  const perform = async (action: 'relative' | 'absolute' | 'reveal' | 'context') => {
    const project = store.output.project;
    if (!project || project.root !== root) return;
    try {
      const result = await project.resolveReference(location.path, reference);
      if (store.output.project !== project) return;
      if (!result.path) return store.toast(result.message!);
      if (action !== 'context') return pathAction(project, result.path, action);
      if (!project.contextFiles.includes(result.path)) project.toggleContext(result.path);
      store.toast('已加入项目上下文');
    } catch (reason) { store.toast(String(reason)); }
  };
  return <ContextTarget label="项目文件操作" items={[
    ['在项目中打开', open],
    preview && ['打开预览', preview],
    ['复制文件名', () => void copyText(location.path.split('/').pop()!, '文件名')],
    ['复制相对路径', () => perform('relative')],
    ['复制完整路径', () => perform('absolute')],
    [`在 ${finder} 中显示`, () => perform('reveal')],
    !store.historyOnly && !/\.(png|jpe?g|gif|webp|avif|bmp|ico|pdf)$/i.test(location.path) && ['加入上下文', () => perform('context')],
  ]}><button className="local-link" title={`在项目中打开 ${text}`} onClick={preview ?? open}>{children}</button></ContextTarget>;
}

function Prose({text}: {text:string}) {
  const root = useContext(ProjectRoot);
  const citations = useContext(CitationLinks);
  if (citations && text.includes('[')) return text.split(/(\[\d+\])/g).map((part,index) => {
    const jump = index % 2 ? citations.get(Number(part.slice(1,-1))) : undefined;
    return jump ? <button className="kb-citation" key={index} onClick={jump} title="查看原文">{part}</button> : part;
  });
  if (!root || !text.includes('.')) return text;
  const parts = text.split(/((?:^|(?<=[\s（(，：、]))(?:\.\/)?[\w@+.-]+(?:\/[\w@+.-]+)*\.[a-zA-Z0-9]{1,16}(?::\d+(?::\d+)?)?(?=$|[\s,，：。)）;；、！]|\.$))/g);
  return parts.map((part,index) => index % 2 && (part.includes('/') || part.includes(':') || /\.(?:tsx?|jsx?|rs|py|go|md|html|css|json|toml|vue|yaml|yml|java|cpp|swift)$/i.test(part))
    ? <FileReference key={index} text={part}>{part}</FileReference> : part);
}

function ExternalLink({ href, label }: { href: string; label?: string }) {
  return useContext(Passive) ? <span>{label}</span> : <a href={href} target="_blank" rel="noreferrer noopener">{label}</a>;
}

function LocalLink({ href, label }: { href: string; label?: string }) {
  const files = useContext(ArtifactLinks);
  const passive = useContext(Passive);
  if (passive) return <span>{label}</span>;
  const path = artifactPath(href);
  const file = files.find(item => item.path === path);
  if (!path || !file) return <FileReference text={href}><span>{label}</span></FileReference>;
  const open = () => store.openArtifact(path);
  if (file.project) return <FileReference text={path} preview={open}>{label}</FileReference>;
  const agent = store.getSnapshot().agentId;
  return <ContextTarget label="产出文件操作" items={[
    ['打开预览', open],
    ['复制文件名', () => void copyText(file.name, '文件名')],
    ['复制相对路径', () => void copyText(path, '相对路径')],
    isTauri() && ['复制完整路径', () => workspaceFile(agent, path, 'copy_path')],
    isTauri() && [`在 ${finder} 中显示`, () => workspaceFile(agent, path, 'reveal_file')],
    !store.historyOnly && ['添加到对话', () => store.attachFile(file)],
  ]}><button className="local-link" onClick={open}>{label}</button></ContextTarget>;
}

/**
 * 极简 Markdown 渲染（无第三方依赖、不走 innerHTML）。
 *
 * 为什么自己写：真实网关的回复是 Markdown（列表、`代码`、**加粗**、围栏代码块），
 * 直接当纯文本渲染会看到一堆星号。引 react-markdown 会带进 60+ 个包，
 * 而桌面端只需要覆盖模型实际会吐的这几种结构。
 *
 * 安全：链接只放行 http/https/mailto，其余按纯文本；正文一律走 React 文本节点，
 * 不拼 HTML 字符串。
 */

const FENCE = /^ {0,3}(`{3,})[ \t]*([^`]*)$/;
const FENCE_END = /^ {0,3}(`{3,})[ \t]*$/;
const HEADING = /^(#{1,6})\s+(.*)$/;
const UL = /^\s*[-*+]\s+(.*)$/;
const OL = /^\s*(\d+)[.)]\s+(.*)$/;
const QUOTE = /^>\s?(.*)$/;
const HR = /^\s*([-*_])\1{2,}\s*$/;

type Alignment = 'left' | 'center' | 'right';
type TableHeader = { headers: string[]; align: Alignment[] };

function tableCells(line: string): string[] | undefined {
  const source = line.trim();
  const cells: string[] = [];
  let cell = '';
  let start = 0;
  for (const match of source.matchAll(/\\[\\|]|`[^`]*`|\|/g)) {
    const token = match[0];
    cell += source.slice(start, match.index);
    start = match.index + token.length;
    if (token === '|') {
      if (match.index !== 0) cells.push(cell.trim());
      cell = '';
    } else {
      cell += token.replaceAll('\\|', '|');
    }
  }
  if (!cells.length && !source.startsWith('|')) return;
  if (start < source.length || cell) cells.push((cell + source.slice(start)).trim());
  return cells.length ? cells : undefined;
}

function tableHeader(line: string, separator?: string): TableHeader | undefined {
  if (!separator?.includes('-') || !line.includes('|') || !/^[\s:|-]+$/.test(separator)) return;
  const markers = tableCells(separator);
  if (!markers || markers.length > 256 || !markers.every(marker => /^:?-+:?$/.test(marker))) return;
  const headers = tableCells(line);
  if (!headers || headers.length !== markers.length) return;
  const align = markers.map<Alignment>(marker => !marker.endsWith(':') ? 'left' : marker.startsWith(':') ? 'center' : 'right');
  return { headers, align };
}

type Block =
  | ({ kind: 'table'; rows: string[][] } & TableHeader)
  | { kind: 'p'; text: string }
  | { kind: 'code'; lang: string; text: string; closed:boolean }
  | { kind: 'h'; level: number; text: string }
  | { kind: 'ul'; items: string[] }
  | { kind: 'ol'; items: string[] }
  | { kind: 'quote'; text: string }
  | { kind: 'hr' };

function parseBlocks(src: string, starts?:number[]): Block[] {
  const lines = src.replace(/\r\n/g, '\n').split('\n');
  const blocks: Block[] = [];
  let i = 0;

  while (i < lines.length) {
    const line = lines[i];

    if (!line.trim()) {
      i += 1;
      continue;
    }

    starts?.push(i+1);
    const fence = FENCE.exec(line);
    if (fence) {
      const width = fence[1].length;
      const info = fence[2].trim();
      const lang = /^blockcell-ui$/i.test(info) ? 'blockcell-ui' : info;
      const body: string[] = [];
      i += 1;
      while (i < lines.length) {
        const end = FENCE_END.exec(lines[i]);
        if (end && end[1].length >= width) break;
        body.push(lines[i]);
        i += 1;
      }
      const closed = i < lines.length;
      if (closed) i += 1;
      blocks.push({ kind: 'code', lang, text: body.join('\n'), closed });
      continue;
    }

    const heading = HEADING.exec(line);
    if (heading) {
      blocks.push({ kind: 'h', level: heading[1].length, text: heading[2] });
      i += 1;
      continue;
    }

    if (HR.test(line)) {
      blocks.push({ kind: 'hr' });
      i += 1;
      continue;
    }

    if (UL.test(line)) {
      const items: string[] = [];
      while (i < lines.length && UL.test(lines[i])) {
        items.push(UL.exec(lines[i])![1]);
        i += 1;
      }
      blocks.push({ kind: 'ul', items });
      continue;
    }

    if (OL.test(line)) {
      const items: string[] = [];
      while (i < lines.length && OL.test(lines[i])) {
        items.push(OL.exec(lines[i])![2]);
        i += 1;
      }
      blocks.push({ kind: 'ol', items });
      continue;
    }

    if (QUOTE.test(line)) {
      const parts: string[] = [];
      while (i < lines.length && QUOTE.test(lines[i])) {
        parts.push(QUOTE.exec(lines[i])![1]);
        i += 1;
      }
      blocks.push({ kind: 'quote', text: parts.join('\n') });
      continue;
    }

    const header = tableHeader(line, lines[i + 1]);
    if (header) {
      i += 2;
      const rows: string[][] = [];
      while (i < lines.length && lines[i].includes('|') && !isBlockStart(lines[i])) {
        const cells = tableCells(lines[i]);
        if (!cells) break;
        rows.push(header.headers.map((_, column) => cells[column] ?? ''));
        i += 1;
      }
      blocks.push({ kind: 'table', ...header, rows });
      continue;
    }

    // 普通段落：连续非空行合成一段，行内换行保留
    const para: string[] = [];
    while (i < lines.length && lines[i].trim() && !isBlockStart(lines[i])) {
      if (para.length && tableHeader(lines[i], lines[i + 1])) break;
      para.push(lines[i]);
      i += 1;
    }
    blocks.push({ kind: 'p', text: para.join('\n') });
  }

  return blocks;
}

function isBlockStart(line: string): boolean {
  return (
    FENCE.test(line) ||
    HEADING.test(line) ||
    UL.test(line) ||
    OL.test(line) ||
    QUOTE.test(line) ||
    HR.test(line)
  );
}

const INLINE = /(\*\*[^*]+\*\*|__[^_]+__|`[^`]+`|~~[^~\n]+~~|\*[^*\n]+\*|(?<!\w)_[^_\n]+_(?!\w)|\[[^\]]+\]\([^)\s]+\))/g;

function renderInline(text: string, keyBase: string): ReactNode[] {
  const out: ReactNode[] = [];
  let last = 0;
  let n = 0;
  for (const match of text.matchAll(INLINE)) {
    const token = match[0];
    const at = match.index ?? 0;
    if (at > last) out.push(<Prose key={`${keyBase}-p${at}`} text={text.slice(last, at)} />);
    const key = `${keyBase}-i${n++}`;

    if (token.startsWith('**') || token.startsWith('__')) {
      out.push(<strong key={key}><Prose text={token.slice(2, -2)} /></strong>);
    } else if (token.startsWith('~~')) {
      out.push(<del key={key}>{token.slice(2,-2)}</del>);
    } else if (token.startsWith('`')) {
      out.push(
        <FileReference key={key} text={token.slice(1,-1)}><code className="md-code">
          {token.slice(1, -1)}
        </code></FileReference>,
      );
    } else if (token.startsWith('[')) {
      const link = /^\[([^\]]+)\]\(([^)\s]+)\)$/.exec(token);
      const href = link?.[2] ?? '';
      const ok = /^(https?:|mailto:)/i.test(href);
      out.push(
        ok ? (
          <ExternalLink key={key} href={href} label={link?.[1]} />
        ) : (
          <LocalLink key={key} href={href} label={link?.[1]} />
        ),
      );
    } else {
      out.push(<em key={key}>{token.slice(1, -1)}</em>);
    }
    last = at + token.length;
  }
  if (last < text.length) out.push(<Prose key={`${keyBase}-tail`} text={text.slice(last)} />);
  return out;
}

/** 段内换行 → <br>，其余走行内规则 */
function renderText(text: string, keyBase: string, start?:number): ReactNode[] {
  const lines = text.split('\n');
  const out: ReactNode[] = [];
  lines.forEach((line, idx) => {
    if (idx > 0) out.push(<br key={`${keyBase}-br${idx}`} />);
    const content = renderInline(line, `${keyBase}-l${idx}`);
    if (start) out.push(<span key={idx} data-source-line={start+idx}>{content}</span>);
    else out.push(...content);
  });
  return out;
}

function inlineText(line: string) {
  return line.replace(INLINE, token => {
    if (token.startsWith('[')) return token.slice(1, token.indexOf(']('));
    const trim = token.startsWith('**') || token.startsWith('__') ? 2 : 1;
    return token.slice(trim, -trim);
  });
}

function tableText(block: Extract<Block, {kind:'table'}>) {
  return [block.headers, ...block.rows].map(row => row.map(inlineText).join('\t')).join('\n');
}

function cardSource(block: Block) {
  return block.kind === 'code' && block.closed && block.lang === 'blockcell-ui' ? block.text : undefined;
}

export function plainText(text: string) {
  const blocks = parseBlocks(text);
  const parsed = cardBlocks({deduplicate:true})(blocks.map(cardSource));
  return blocks.map((block,index) => {
    if (block.kind === 'table') return tableText(block);
    if (block.kind === 'code') {
      const card = parsed[index];
      if (card === false) return '';
      return card ? cardText(card) : block.text;
    }
    if (block.kind === 'hr') return '—';
    if ('items' in block) return block.items.map((item, index) => `${block.kind === 'ol' ? `${index + 1}.` : '•'} ${inlineText(item)}`).join('\n');
    return inlineText(block.text);
  }).join('\n\n');
}

export function Markdown({ text, foldCode = false, passive = false, compact, projectRoot, preview, cards, messageId, replyMenu }: { text: string; foldCode?: boolean; passive?: boolean; compact?:boolean; projectRoot?:string; preview?:boolean; messageId?:string; replyMenu?:ReactNode; cards?:'streaming'|'ready'|'history' }) {
  const composer = useContext(MessageComposer);
  const [collapsed, collapse] = useState(false);
  const selection = usePreviewSelection();
  const {starts,blocks} = useMemo(() => {
    const starts = preview ? [] as number[] : undefined;
    return {starts,blocks:parseBlocks(text,starts)};
  }, [text,preview]);
  const parseCards = useMemo(() => cardBlocks({deduplicate:true}),[messageId]);
  const parsed = useMemo(() => cards && !preview && !passive ? parseCards(blocks.map(cardSource)) : [], [blocks, cards, preview, passive, parseCards]);
  const long = foldCode && (blocks.length > 18 || text.length > 4000);
  let cardNumber = 0;
  return (
    <ProjectRoot.Provider value={passive ? undefined : projectRoot}><Passive.Provider value={passive}>
    {long && <button className="reply-fold" aria-expanded={!collapsed} onClick={() => collapse(!collapsed)}>{collapsed ? '展开完整回复' : '收起长回复'}</button>}
    {selection.popup}
    <ContextTarget label="回复操作" menu={replyMenu}><div className="md" hidden={long && collapsed} onContextMenu={preview && !passive ? selection.onContextMenu : undefined}>
      {blocks.map((block, idx) => {
        const key = `b${idx}`;
        const start = starts?.[idx];
        switch (block.kind) {
          case 'table':
            return <div key={key} className="table-wrap" data-source-line={start}>
              {!passive && <CopyButton label="复制表格" text={tableText(block)} />}
              <div className="md-table">
              <table>
                <thead><tr>{block.headers.map((cell, column) => (
                  <th key={column} scope="col" style={{ textAlign: block.align[column] }}>{renderInline(cell, `${key}-h${column}`)}</th>
                ))}</tr></thead>
                <tbody>{block.rows.map((row, index) => <tr key={index} data-source-line={start && start+index+2}>{row.map((cell, column) => (
                  <td key={column} style={{ textAlign: block.align[column] }}>{renderInline(cell, `${key}-${index}-${column}`)}</td>
                ))}</tr>)}</tbody>
              </table>
            </div></div>;
          case 'code': {
            if (cards && !preview && !passive && block.lang === 'blockcell-ui') {
              cardNumber++;
              if (!block.closed && cards === 'streaming') return <div className="chat-card-pending" role="status" key={key}>正在整理数据…</div>;
              const card = parsed[idx];
              if (card === false) return null;
              if (card) return <ChatCardView key={`${key}:${block.text}`} cacheKey={`${messageId}:${key}:${block.text}`} messageId={messageId} ordinal={cardNumber} card={card} allowPlugin={cards === 'ready'} />;
            }
            const flow = /^flowchart(?:\.js)?(?:\s+(TD|LR|BT|RL|TB))?$/i.exec(block.lang);
            if (block.closed && (flow || block.lang.toLowerCase() === 'mermaid')) {
              const diagram = <Diagram key={key} language={flow ? 'flowchart' : 'mermaid'} direction={flow?.[1]?.toUpperCase()} text={block.text} passive={passive} />;
              return start ? <div key={key} data-source-line={start}>{diagram}</div> : diagram;
            }
            const code = (
              <ContextTarget key={key} label="代码操作" items={replyMenu ? [
                ['复制代码', () => void copyText(block.text, '代码')],
                !!composer && ['引用代码', () => composer.current?.quote(block.text)],
              ] : undefined}><div className="md-code-block" data-source-line={start}>
                <div className="md-code-tools"><span>{block.lang || '代码'}</span>{!passive && <CopyButton text={block.text} label="复制代码" />}</div>
                <pre className="code md-pre"><code>{block.text}</code></pre>
              </div></ContextTarget>
            );
            if (cards && !preview && !passive && block.lang === 'blockcell-ui') return <details className="folded-code chat-card-invalid" key={key}>
              <summary>卡片暂时无法展示 · 查看原文</summary>{code}
            </details>;
            const lines = foldCode ? block.text.split('\n').length : 0;
            return lines > (compact ? 15 : 20) ? <details className="folded-code" key={key}>
              <summary>{block.lang || '代码'} · {lines} 行</summary>{code}
            </details> : code;
          }
          case 'h': {
            const Tag = (`h${preview ? block.level : Math.min(block.level + 2, 6)}`) as 'h3';
            return (
              <Tag className="md-h" key={key} data-source-line={start}>
                {renderInline(block.text, key)}
              </Tag>
            );
          }
          case 'ul':
            return (
              <ul className="md-list" key={key}>
                {block.items.map((item, i) => {
                  const task = /^\[([ xX])\]\s+/.exec(item);
                  return <li key={`${key}-${i}`} data-source-line={start && start+i} style={task ? {listStyle:'none'} : undefined}>
                    {task && <input type="checkbox" disabled checked={task[1] !== ' '} />}
                    {renderInline(task ? item.slice(task[0].length) : item, `${key}-${i}`)}</li>;
                })}
              </ul>
            );
          case 'ol':
            return (
              <ol className="md-list" key={key}>
                {block.items.map((item, i) => (
                  <li key={`${key}-${i}`} data-source-line={start && start+i}>{renderInline(item, `${key}-${i}`)}</li>
                ))}
              </ol>
            );
          case 'quote':
            return (
              <blockquote className="md-quote" key={key}>
                {renderText(block.text, key, start)}
              </blockquote>
            );
          case 'hr':
            return <hr className="md-hr" key={key} data-source-line={start} />;
          default:
            return <p key={key}>{renderText(block.text, key, start)}</p>;
        }
      })}
    </div></ContextTarget></Passive.Provider></ProjectRoot.Provider>
  );
}
