import { Dropdown } from '../../components/Dropdown';
import { useMemo, useState } from 'react';
import { copyText } from '../../lib/clipboard';
import { decode, parseDelimited } from './registry';
import { fileSource, useResource, type Location } from './source';

async function ods(location: Location, signal: AbortSignal, sheet: number, offset: number) {
  const bytes = await fileSource(location, signal).member('content.xml');
  if (bytes.length > 6 * 1024 ** 2) throw new Error('工作簿超过预览上限');
  const source = decode(bytes);
  if (/<!ENTITY/i.test(source)) throw new Error('不支持包含自定义实体的工作簿');
  const xml = new DOMParser().parseFromString(source, 'application/xml');
  const sheets = Array.from(xml.getElementsByTagNameNS('*', 'table'));
  const names = sheets.map((table, index) => table.getAttribute('table:name') ?? `表 ${index + 1}`);
  if (!sheets[sheet]) throw new Error('未找到工作表');
  const rows: string[][] = [];
  let total = 0, width = 0;
  function repeat(node: Element, axis: string) {
    const count = Number(node.getAttribute(`table:number-${axis}-repeated`) ?? 1);
    if (!Number.isSafeInteger(count) || count < 1 || count > 1048576) throw new Error('工作表范围无效');
    return count;
  }
  for (const row of sheets[sheet].getElementsByTagNameNS('*', 'table-row')) {
    const end = total + repeat(row, 'rows');
    if (end > offset && total < offset + 200) {
      const cells: string[] = [];
      for (const cell of row.children) {
        if (cells.length >= 128) break;
        const count = Math.min(128 - cells.length, repeat(cell, 'columns'));
        cells.push(...Array(count).fill((cell.textContent || cell.getAttribute('office:value') || '').slice(0, 4096)));
      }
      width = Math.max(width, cells.length);
      for (let index = Math.max(offset, total); index < Math.min(offset + 200, end); index++) rows.push(cells);
    }
    total = end;
  }
  return { names, total, width, rows };
}

export default function Workbook({ location, text }: { location: Location; text?: string }) {
  const [sheet, choose] = useState(0);
  const [offset, seek] = useState(0);
  const [query, search] = useState('');
  const [sort, order] = useState(0);
  const csv = useMemo(() => text === undefined ? undefined : parseDelimited(text, /\.tsv$/i.test(location.entry ?? location.path) ? '\t' : ','), [text, location]);
  const { value, error } = useResource(async signal => {
    if (/\.ods$/i.test(location.entry ?? location.path)) return ods(location, signal, sheet, offset);
    if (!csv) return fileSource(location, signal).sheet(sheet, offset);
    return { names: ['数据'], rows: csv.slice(offset, offset + 200), total: csv.length, width: csv.reduce((max, row) => Math.max(max, row.length), 0) };
  }, [location, csv, offset, sheet]);
  if (!value) return <div className="insp-empty">{error || '正在读取表格…'}</div>;
  const rows = value.rows.map((row, index) => ({ row, number: index + offset + 1 })).filter(({ row }) => !query || row.some(cell => cell.includes(query)));
  const column = Math.abs(sort) - 1;
  if (sort) rows.sort((left, right) => Math.sign(sort) * (left.row[column] ?? '').localeCompare(right.row[column] ?? '', 'zh-CN', { numeric: true }));
  return <><div className="pv-tools">{value.names.length > 1 && <Dropdown label="工作表" value={String(sheet)} searchable={value.names.length > 7}
    choose={next => { choose(Number(next)); seek(0); order(0); search(''); }} items={value.names.map((label, index) => ({ value: String(index), label }))} />}
    <input type="search" placeholder="查找本页" value={query} onChange={event => search(event.target.value)} />
    {query && <small>{rows.length} 条匹配</small>}
    <button disabled={!rows.length} onClick={() => void copyText(rows.map(({ row }) => row.join('\t')).join('\n'), '当前结果')}>复制本页</button></div>
    <div className="pv-scroll"><table className="pv-sheet"><thead><tr><th>#</th>{Array.from({ length: Math.min(value.width, 128) }, (_, index) =>
      <th key={index}><button onClick={() => order(sort === index + 1 ? -sort : index + 1)}>列 {index + 1} {column === index && (sort > 0 ? '↑' : '↓')}</button></th>)}</tr></thead>
      <tbody>{rows.map(({ row, number }) => <tr key={number}><th>{number}</th>{row.map((cell, index) => <td key={index}>{cell}</td>)}</tr>)}</tbody></table></div>
    <div className="pv-tools"><button disabled={!offset} onClick={() => seek(offset - 200)}>上一页</button>
      {value.total ? offset + 1 : 0}–{offset + value.rows.length} / {value.total} 行 {value.width >= 128 && ' · 最多 128 列'}{csv && value.total >= 10000 && ' · 仅前一万行'}
      <button disabled={offset + 200 >= value.total} onClick={() => seek(offset + 200)}>下一页</button></div></>;
}
