import { createReadStream } from 'node:fs';
import { readdir } from 'node:fs/promises';
import { createInterface } from 'node:readline';
import { join } from 'node:path';
import { pathToFileURL } from 'node:url';
import { cardBlocks } from '../src/lib/chat-ui.ts';

export function inspectAnswer(answer) {
  const sources = [];
  const prose = [];
  let fence;
  for (const line of answer.split(/\r?\n/)) {
    if (fence) {
      const end = /^ {0,3}(`{3,})[ \t]*$/.exec(line);
      if (end && end[1].length >= fence.width) {
        if (fence.card) sources.push(fence.lines.join('\n'));
        fence = undefined;
      } else if (fence.card) fence.lines.push(line);
      continue;
    }
    const start = /^ {0,3}(`{3,})[ \t]*([^`]*)$/.exec(line);
    if (start) fence = {width:start[1].length,card:start[2].trim().toLowerCase() === 'blockcell-ui',lines:[]};
    else prose.push(line);
  }
  const parsed = cardBlocks({deduplicate:true})(sources);
  const duplicates = parsed.filter(card => card === false).length;
  const cards = parsed.filter(Boolean);
  return {cards, duplicates, invalid:sources.length - duplicates - cards.length + Number(!!fence?.card), prose:prose.join('\n').trim()};
}

const same = (values, expected) => JSON.stringify(values) === JSON.stringify(expected);
const checks = {
  simple: (cards,prose) => !cards.length && !!prose && !prose.includes('blockcell-ui'),
  trend: cards => cards.length === 1 && cards[0].type === 'chart' && same(cards[0].series[0].values,[12,18,15,23,20]),
  comparison: cards => {
    const [card] = cards;
    if (cards.length !== 1 || card.type !== 'compare' || card.options.length !== 2) return false;
    const matches = (name,price,space) => {
      const index = card.options.findIndex(option => option.includes(name));
      const has = (pattern,value) => card.rows.some(row => pattern.test(row.name) && Number(String(row.values[index]).match(/\d+(?:\.\d+)?/)?.[0]) === value);
      return index >= 0 && has(/月|价|费/,price) && has(/空间|容量|存储/,space);
    };
    return matches('基础',20,10) && matches('专业',40,30);
  },
  mix: cards => {
    const board = cards.find(card => card.type === 'dashboard');
    const donut = cards.find(card => card.type === 'donut');
    return cards.length === 2 && board?.series.some(item => same(item.values,[10,20,30]))
      && board.series.some(item => same(item.values,[100,300,500])) && donut?.items.some(item => item.value === 36)
      && donut.items.some(item => item.value === 24);
  },
  follow: cards => cards.length === 1 && cards[0].type === 'chart' && cards[0].style === 'bar'
    && cards[0].series.length === 1 && cards[0].series[0].name.includes('杭州') && same(cards[0].series[0].values,[17,21]),
};

export function assess(id, answer) {
  const {cards,prose,invalid,duplicates} = inspectAnswer(answer);
  const pass = !invalid && !duplicates && !!checks[id]?.(cards,prose);
  return {id,pass,types:cards.map(card => card.type),invalid,duplicates};
}

async function replay(directory) {
  const totals = {sessions:0,answers:0,withCards:0,invalid:0,duplicates:0,unreadable:0,types:{}};
  for (const file of await readdir(directory,{withFileTypes:true})) {
    if (!file.isFile() || !/^ws_.*\.jsonl$/.test(file.name)) continue;
    totals.sessions++;
    const input = createReadStream(join(directory,file.name));
    for await (const line of createInterface({input,crlfDelay:Infinity})) {
      let row;
      try { row = JSON.parse(line); } catch { totals.unreadable++; continue; }
      if (row?.role !== 'assistant' || typeof row.content !== 'string' || !row.content.trim() || row.tool_calls?.length) continue;
      totals.answers++;
      if (!/blockcell-ui/i.test(row.content)) continue;
      const {cards,invalid,duplicates} = inspectAnswer(row.content);
      totals.withCards += Number(cards.length > 0);
      totals.invalid += invalid;
      totals.duplicates += duplicates;
      for (const card of cards) totals.types[card.type] = (totals.types[card.type] ?? 0) + 1;
    }
  }
  console.log(JSON.stringify(totals));
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  if (process.argv[2] === '--sessions' && process.argv[3]) await replay(process.argv[3]);
  else if (process.argv[2] === '--score') {
    const pending = new Set(Object.keys(checks));
    for await (const line of createInterface({input:process.stdin})) {
      const {id,response} = JSON.parse(line);
      if (!pending.delete(id)) throw Error('未知或重复的评测项');
      const result = assess(id,response);
      console.log(JSON.stringify(result));
      if (!result.pass) process.exitCode = 1;
    }
    if (pending.size) throw Error(`缺少评测项：${[...pending].join(', ')}`);
  } else console.log('使用 --sessions <目录> 离线统计，或 --score 从标准输入检查五条模型回答。');
}
