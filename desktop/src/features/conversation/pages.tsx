import { useEffect, useMemo, useReducer, type ReactNode } from 'react';

type Page<T> = { request: AbortController; rows?: T[]; error?: boolean; bytes: number };

export function useHistoryPages<T>(identity: object | undefined, window: {start:number; end:number; pinned?:number},
  count: number, size: number, load: (start:number, end:number, signal:AbortSignal) => Promise<T[]>) {
  const pages = useMemo(() => new Map<number,Page<T>>(), [identity]);
  const [revision, update] = useReducer(value => value + 1, 0);
  const first = Math.floor(window.start / size);
  const last = Math.ceil(Math.min(window.end, count) / size);
  const pinned = window.pinned === undefined ? -1 : Math.floor(window.pinned / size);
  useEffect(() => () => {
    for (const page of pages.values()) page.request.abort();
    pages.clear();
  }, [pages]);
  useEffect(() => {
    for (let key = first; key < last; key++) {
      const current = pages.get(key);
      if (current && (!current.rows || current.rows.length === Math.min(size,count-key*size))) {
        pages.delete(key); pages.set(key,current); continue;
      }
      const page: Page<T> = { request:new AbortController(), bytes:0 };
      pages.set(key,page);
      const start = key * size, end = Math.min(start + size,count);
      void load(start,end,page.request.signal).then(rows => {
        if (page.request.signal.aborted) return;
        if (rows.length !== end-start) throw new Error('历史记录已更新');
        page.rows = rows;
        page.bytes = JSON.stringify(rows).length * 2;
        update();
      }).catch(() => {
        if (!page.request.signal.aborted) { page.error = true; update(); }
      });
    }
    let bytes = Array.from(pages.values()).reduce((sum,page)=>sum+page.bytes,0);
    for (const [key,page] of pages) {
      if (key === pinned || (key >= first && key < last)) continue;
      if (page.rows && bytes <= 6*1024*1024 && pages.size <= 3) continue;
      bytes -= page.bytes;
      page.request.abort();
      pages.delete(key);
    }
  }, [pages, first, last, pinned, size, count, revision]);
  return (index:number, render:(value:T)=>ReactNode) => {
    const key = Math.floor(index / size);
    const page = pages.get(key);
    const row = page?.rows?.[index % size];
    if (row !== undefined) return render(row);
    return <div className="history-placeholder">{page?.error
      ? <button className="btn" onClick={()=>{pages.delete(key);update();}}>历史加载失败，点击重试</button>
      : '正在加载历史…'}</div>;
  };
}
