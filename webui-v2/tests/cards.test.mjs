import test from 'node:test'
import assert from 'node:assert/strict'
import {cardRequest,readCards} from '../src/cards.ts'
import {cardBlocks} from '../../desktop/src/lib/chat-ui.ts'

const source = JSON.stringify({type:'metrics',title:'概览',items:[{name:'数量',value:42}]})
const fence = '```blockcell-ui\n' + source + '\n```'
function parse(...blocks) {
  let offset = 0
  const nodes = blocks.map(text => {
    const start = offset
    offset += text.length + 2
    return {type:'code',lang:'blockcell-ui',value:text.split('\n')[1],position:{start:{offset:start},end:{offset:start+text.length}}}
  })
  return [...readCards(blocks.join('\n\n'),nodes).values()]
}

test('only normal conversations negotiate v3, never projects or commands', () => {
  assert.deepEqual(cardRequest('展示趋势'),{chat_ui:1,chat_ui_max:3})
  assert.deepEqual(cardRequest('  /help'),{})
  assert.deepEqual(cardRequest('展示趋势','project'),{})
})

test('streamed prose following a complete card preserves the parsed chart identity', () => {
  const parseBlocks = cardBlocks({deduplicate:true})
  const nodes = [{type:'code',lang:'blockcell-ui',value:source,position:{start:{offset:0},end:{offset:fence.length}}}]
  const first = readCards(fence,nodes,parseBlocks).get(0)
  assert.equal(first.card,readCards(fence+'\n\n后续说明',nodes,parseBlocks).get(0).card)
})

test('only complete fences render, duplicate and invalid cards stay inert', () => {
  const cards = parse(fence,fence,fence.replace('42','42,"action":"send"'),fence.slice(0,-1))
  assert.equal(cards[0].card.type,'metrics')
  assert.equal(cards[1].card,false)
  assert.equal(cards[2].card,null)
  assert.equal(cards[3].closed,false)
  assert.equal(parse(fence.replaceAll('```','~~~~'))[0].card.title,'概览')
  assert.equal(parse(...Array(7).fill(fence))[6].card,null)
})
