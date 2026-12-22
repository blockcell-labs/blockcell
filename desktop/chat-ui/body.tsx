import { useId, useLayoutEffect, useRef, type ComponentType, type ReactNode } from 'react';
import { createPluginUI } from '../plugin-sdk/ui/components.js';
import icons from '../plugin-sdk/icons.json';
import type { ChatCard, ChartStyle } from '../src/lib/chat-ui';
import '../plugin-sdk/ui/components.css';
import '../src/components/chat-card.css';
import '../src/components/work-card.css';

type Data<Kind extends ChatCard['type']> = Extract<ChatCard, {type: Kind}>;

export type CardState = WorkState & {
  style?: ChartStyle;
  index?: number; details?: boolean; expanded?: boolean; open?: number[]; values?: string[]; differences?: boolean;
  query?: string; sort?: {column:number; direction:number};
};
export type SelectorProps = {label:string; value:string; choose:(value:string) => void; items:{value:string;label:string}[]; variant:'standard'};
type Host = {Dropdown:ComponentType<SelectorProps>; append?:(text:string) => void; source?:(path:string,line:number) => ReactNode};
type Controls = {state: CardState; update: (patch: CardState) => void};

function Plot({card, index, style}: {card: Data<'chart' | 'dashboard' | 'donut'>; index: number; style?:ChartStyle}) {
  const host = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const root = host.current!;
    const ui = createPluginUI(root.ownerDocument, icons);
    const graph = card.type !== 'donut'
      ? ui.chart({label:card.series[index].name, labels:card.labels, values:card.series[index].values, type:style ?? card.style ?? 'area'})
      : ui.donut({label:card.unit ? `合计 · ${card.unit}` : '合计',items:card.items.map(item => ({label:item.name,value:item.value}))});
    root.replaceChildren(graph);
    return () => root.replaceChildren();
  }, [card,index,style]);
  return <div className="chat-plot" ref={host} />;
}

function Comparison({card,state,update}: {card:Data<'compare'>} & Controls) {
  const different = card.rows.filter(row => row.values.some(value => String(value) !== String(row.values[0])));
  const rows = state.differences ? different : card.rows;
  return <>
    <div className="chat-card-head"><span className="chat-caption">{card.options.length} 个选项 · {different.length} / {card.rows.length} 项不同</span>
      <label className="chat-diff"><input type="checkbox" checked={!!state.differences} onChange={event => update({differences:event.target.checked})} />只看差异</label>
    </div>
    {rows.length ? <div className="chat-data chat-compare" tabIndex={0}><table aria-label={card.title}>
      <thead><tr><th scope="col">维度</th>{card.options.map(option => <th key={option} scope="col">{option}</th>)}</tr></thead>
      <tbody>{rows.map(row => <tr key={row.name}><th scope="row">{row.name}</th>{row.values.map((value,index) => <td key={index}>{value}</td>)}</tr>)}</tbody>
    </table></div> : <span className="chat-caption" role="status">所有选项在这些维度上都相同</span>}
  </>;
}

function Sparkline({series}: {series:Data<'dashboard'>['series'][number]}) {
  const host = useRef<HTMLSpanElement>(null);
  useLayoutEffect(() => {
    const root = host.current!;
    const ui = createPluginUI(root.ownerDocument,icons);
    root.replaceChildren(ui.sparkline({label:series.name,values:series.values}));
    return () => root.replaceChildren();
  }, [series]);
  return <span className="chat-mini" ref={host} aria-hidden="true" />;
}

function TrendView({card,state,update,Dropdown}: Pick<Host,'Dropdown'> & {card:Data<'chart'|'dashboard'>} & Controls) {
  const {index = 0, details = false} = state;
  const selected = card.series[index];
  const unit = card.type === 'dashboard' ? card.series[index].unit : card.unit;
  return <>
    {card.type === 'dashboard' ? <>
      <span className="chat-caption">{card.labels.at(-1)} · 当期指标</span>
      <div className="chat-metrics">{card.series.map((series,position) => <button type="button" className="chat-metric" key={series.name}
        aria-pressed={index === position} onClick={() => update({index:position,query:'',sort:undefined})}>
        <span>{series.name}</span><strong>{series.values.at(-1)} <small>{series.unit}</small></strong><Sparkline series={series} />
      </button>)}</div>
    </> : card.series.length > 1 && <div className="chat-series">{card.series.map((series,position) => <button key={position} aria-pressed={index === position} onClick={() => update({index:position})}>{series.name}</button>)}</div>}
    <div className="chat-card-head"><span>{selected.name} · {Math.min(...selected.values)} – {Math.max(...selected.values)} {unit}</span>
      <div className="chat-chart-tools">
        {!details && <Dropdown variant="standard" label="图形类型" value={state.style ?? card.style ?? 'area'}
          choose={style => update({style:style as ChartStyle})} items={[
            {value:'area',label:'面积图'}, {value:'line',label:'折线图'}, {value:'bar',label:'柱状图'},
          ]} />}
        <button className="chat-link" aria-pressed={details} onClick={() => update({details:!details})}>{details ? '查看趋势' : '查看明细'}</button>
      </div></div>
    {details ? <DataTable state={state} update={update} columns={['项目',selected.name + (unit ? ` (${unit})` : '')]} rows={card.labels.map((label,position) => [label,selected.values[position]])} /> : <Plot card={card} index={index} style={state.style} />}
  </>;
}

function DataTable({columns, rows, state, update}: Pick<Data<'table'>,'columns'|'rows'> & Controls) {
  const {query = '', sort} = state;
  const filter = query.trim().toLowerCase();
  const visible = rows.filter(row => row.some(cell => String(cell).toLowerCase().includes(filter)));
  if (sort) visible.sort((first, second) => {
    const left = first[sort.column], right = second[sort.column];
    return sort.direction * (typeof left === 'number' && typeof right === 'number' ? left - right
      : String(left).localeCompare(String(right), 'zh-CN', {numeric:true}));
  });
  return <>
    <div className="chat-filter">
      <input type="search" aria-label="筛选表格" placeholder="筛选表格…" value={query} onChange={event => update({query:event.target.value})} />
      <span className="chat-caption" role="status">{filter ? `${visible.length} / ` : ''}{rows.length} 条</span>
      {(query || sort) && <button className="chat-link" onClick={() => update({query:'',sort:undefined})}>重置</button>}
    </div>
    <div className="chat-data" tabIndex={0}><table><thead><tr>{columns.map((label,column) => {
      const direction = sort?.column === column ? sort.direction : 0;
      return <th scope="col" key={column} aria-sort={!direction ? 'none' : direction > 0 ? 'ascending' : 'descending'}>
        <button type="button" onClick={() => update({sort:direction === -1 ? undefined : {column, direction:direction === 1 ? -1 : 1}})}>{label} {direction === 1 ? '↑' : direction === -1 ? '↓' : '↕'}</button>
      </th>;
    })}</tr></thead><tbody>{visible.map((row,index) => <tr key={index}>{row.map((cell,column) => <td key={column}>{cell}</td>)}</tr>)}</tbody></table></div>
    {!visible.length && <span role="status">没有匹配项，请调整筛选条件</span>}
  </>;
}

function Choices({card, state, update, Dropdown, append}: Host & {card: Data<'form'>} & Controls) {
  const values = state.values ?? card.fields.map(field => field.options[0]);
  return <div className="chat-choices">
    {card.fields.map((field,index) => <div key={index}>{field.label}
      <Dropdown variant="standard" label={field.label} value={values[index]} items={field.options.map(value => ({value,label:value}))}
        choose={value => { const next = [...values]; next[index] = value; update({values:next}); }} />
    </div>)}
    {append && <button className="btn primary" onClick={() => append(`关于「${card.title}」，我的选择是：\n` +
      card.fields.map((field,index) => `${field.label}：${values[index]}`).join('\n'))}>填入对话框</button>}
  </div>;
}

export type WorkState = {
  checked?:boolean[]; pendingOnly?:boolean; reverse?:boolean; choice?:number; expanded?:boolean;
};
type WorkData = Extract<ChatCard,{type:'knowledge'|'timeline'|'tasks'|'decision'}>;

function WorkCard({card,state,update,source,append}: Pick<Host,'source'|'append'> & {card:WorkData; state:WorkState; update:(patch:WorkState) => void}) {
  const group = useId();
  switch (card.type) {
    case 'knowledge':
      return <div className="work-summaries">
        {card.items.slice(0,state.expanded ? undefined : 3).map((item,index) => {
          return <div key={index} className="work-summary">
            <strong>{item.name}</strong><div>{item.text}</div>
            {source?.(item.path,item.line) ?? <small className="chat-caption">{item.path} · 第 {item.line} 行 · 原文未关联</small>}
          </div>;
        })}
        {card.items.length > 3 && <button className="chat-link" aria-expanded={!!state.expanded} onClick={() => update({expanded:!state.expanded})}>
          {state.expanded ? '收起摘要' : `展开其余 ${card.items.length - 3} 条摘要`}
        </button>}
      </div>;
    case 'timeline': {
      const entries = state.reverse ? [...card.items].reverse() : card.items;
      return <>
        <div className="chat-card-head"><span className="chat-caption">{entries.length} 个节点</span>
          {entries.length > 1 && <button className="chat-link" aria-pressed={!!state.reverse} onClick={() => update({reverse:!state.reverse})}>{state.reverse ? '恢复正序' : '倒序查看'}</button>}
        </div>
        <ol className="work-timeline">{entries.map((item,index) => <li key={index}>
          <span>{item.date}</span><div><strong>{item.name}</strong>{item.text && <div className="chat-caption">{item.text}</div>}</div>
        </li>)}</ol>
      </>;
    }
    case 'tasks': {
      const checked = state.checked ?? card.items.map(item => item.done);
      const done = checked.filter(Boolean).length;
      return <>
        <div className="chat-card-head"><strong role="status">已完成 {done} / {checked.length}</strong>
          <label className="chat-diff"><input type="checkbox" checked={!!state.pendingOnly} onChange={event => update({pendingOnly:event.target.checked})} />只看未完成</label>
        </div>
        <progress className="work-progress" aria-label="清单进度" value={done} max={checked.length} />
        <div className="work-tasks">{card.items.map((item,index) => state.pendingOnly && checked[index] ? null :
          <label key={index}><input type="checkbox" checked={checked[index]} onChange={event => {
            const next = [...checked];
            next[index] = event.target.checked;
            update({checked:next});
          }} /><span>{item.name}</span></label>)}
          {state.pendingOnly && done === checked.length && <span className="chat-caption">没有未完成的事项</span>}
        </div>
        <div className="chat-card-head"><small className="chat-caption">临时清单 · 勾选不会执行任务</small>
          {state.checked && <button className="chat-link" onClick={() => update({checked:undefined,pendingOnly:false})}>恢复初始进度</button>}
        </div>
      </>;
    }
    case 'decision': {
      const selected = state.choice === undefined ? undefined : card.options[state.choice];
      return <>
        <div className="work-options" role="radiogroup" aria-label={card.title}>{card.options.map((option,index) =>
          <label key={option.name}><input type="radio" name={group} checked={state.choice === index} onChange={() => update({choice:index})} />
            <span><strong>{option.name}</strong><span className="chat-caption">{option.text}</span></span>
          </label>)}</div>
        {append && <div><button className="btn primary" disabled={!selected} onClick={() => {
          if (selected) append(`关于「${card.title}」，我选择「${selected.name}」。`);
        }}>填入对话框</button></div>}
      </>;
    }
  }
}

export function CardBody({card,state,update,...host}: {card:ChatCard} & Controls & Host) {
  const {expanded = false, open = [0]} = state;
  return <>
    {card.description && <span className="chat-caption">{card.description}</span>}
    {(card.type === 'knowledge' || card.type === 'timeline' || card.type === 'tasks' || card.type === 'decision') &&
      <WorkCard {...host} card={card} state={state} update={update} />}
    {card.type === 'metrics' && <div className="chat-metrics">{card.items.map(item => <div className="chat-metric" key={item.name}>
      <span>{item.name}</span><strong>{item.value} <small>{item.unit}</small></strong>{item.hint && <small>{item.hint}</small>}
    </div>)}</div>}
    {card.type === 'compare' && <Comparison card={card} state={state} update={update} />}
    {(card.type === 'chart' || card.type === 'dashboard') && <TrendView Dropdown={host.Dropdown} card={card} state={state} update={update} />}
    {card.type === 'donut' && <Plot card={card} index={0} />}
    {card.type === 'table' && <DataTable state={state} update={update} columns={card.columns} rows={card.rows} />}
    {card.type === 'list' && <div className="chat-items">{card.items.slice(0,expanded ? undefined : 3).map((item,position) =>
      <details key={position} open={open.includes(position)}><summary onClick={event => {
        event.preventDefault();
        update({open:open.includes(position) ? open.filter(value => value !== position) : [...open,position]});
      }}>{item.name}</summary><div>{item.text}</div></details>)}
      {card.items.length > 3 && <button className="chat-link" aria-expanded={expanded} onClick={() => update({expanded:!expanded})}>{expanded ? '收起' : `展开全部 ${card.items.length} 条`}</button>}
    </div>}
    {card.type === 'form' && <Choices {...host} card={card} state={state} update={update} />}
  </>;
}
