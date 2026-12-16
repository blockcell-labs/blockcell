import { useEffect, useMemo, useRef, useState } from 'react';
import { changedText, splitPatch } from './model';

export type Preview = { title: string; text: string };

function cell(line?: string, other?: string) {
  if (!line || !other || line[0] === ' ' || line.length + other.length > 8192) return line;
  const [prefix, middle, suffix] = changedText(line.slice(1), other.slice(1));
  return <>{line[0]}{prefix}{middle && <mark>{middle}</mark>}{suffix}</>;
}

export function Patch({ preview, back, wide }: {
  wide: boolean; preview: Preview; back: () => void;
}) {
  const { text } = preview;
  const patch = useRef<HTMLDivElement>(null);
  const [current, move] = useState(-1);
  const [mode, pair] = useState<boolean>();
  const paired = mode ?? wide;
  const lines = useMemo(() => text.split('\n'), [text]);
  const count = lines.length > 10000 ? 0 : lines.filter(line => line.startsWith('@@')).length;
  const rows = useMemo(() => paired && count ? splitPatch(text) : undefined, [paired, count, text]);
  function navigate(step: number) {
    const index = current < 0 ? (step > 0 ? 0 : count - 1) : (current + step + count) % count;
    const target = patch.current?.querySelectorAll<HTMLElement>('.hunk')[index];
    if (target && patch.current) patch.current.scrollTop = target.offsetTop;
    move(index);
  }
  useEffect(() => { move(-1); patch.current?.scrollTo(0, 0); }, [preview, paired]);
  let hunk = -1;
  function header(line: string, index: number) {
    if (!line.startsWith('@@')) return <span key={index} className={line.startsWith('+') ? 'added' : line.startsWith('-') ? 'removed' : ''}>{line}{'\n'}</span>;
    const number = ++hunk;
    return <span key={index} className="hunk" aria-current={current === number}>
      {line}</span>;
  }
  return <>
    <div className="project-tools"><button onClick={back}>返回</button><span title={preview.title}>{preview.title}</span>
      {count > 0 && <><button aria-pressed={paired} onClick={() => pair(!paired)}>{paired ? '单栏' : '双栏'}</button>
        <button aria-label="上一处修改" onClick={() => navigate(-1)}>↑</button>{current + 1}/{count}<button aria-label="下一处修改" onClick={() => navigate(1)}>↓</button></>}
    </div>
    <div ref={patch} className="project-patch">{rows ? rows.map((row, index) => row.header !== undefined ? header(row.header, index) :
      <div key={index} className="project-pair"><span className={row.left?.startsWith('-') ? 'removed' : ''}>{cell(row.left, row.right)}</span><span className={row.right?.startsWith('+') ? 'added' : ''}>{cell(row.right, row.left)}</span></div>) : lines.length > 10000 ? text : !text ? '没有差异' : lines.map(header)}</div>
  </>;
}
