import {test} from 'node:test'
import assert from 'node:assert/strict'
import {protocol, history, completed, visible, approvalText, regeneration} from '../src/session.ts'
import {runLabel, terminalReceipt, toolStage} from '../../desktop/src/lib/web-run-state.ts'

test('a completed receipt can confirm a reply beyond the user message page',()=>{
  const tail = [{role:'tool',content:'output'},{role:'assistant',content:'done'}]
  assert.equal(completed(tail,0),false)
  assert.equal(completed(tail,0,true),true)
  assert.equal(completed([{role:'assistant',tool_calls:[{}]}],0,true),false)
})

test('a pending checkpoint is not a failure until the matching run ends', () => {
  assert.equal(runLabel('accepted'),'任务执行中')
  assert.equal(runLabel('waiting'),'等待授权')
  assert.equal(runLabel('failed'),'此轮回复未完成：任务执行失败')
  assert.equal(runLabel('interrupted'),'此轮回复未完成：服务已重启')
  const saved = {id:'new',chat:'chat',status:'failed'}
  assert.equal(terminalReceipt(saved,'chat','new'),true)
  assert.equal(terminalReceipt(saved,'chat','old'),false)
  assert.equal(terminalReceipt(saved,'other','new'),false)
  assert.equal(terminalReceipt({...saved,status:'accepted'},'chat','new'),false)
  assert.equal(toolStage('camera_capture',true),'拍照失败，正在整理回复')
  assert.equal(toolStage('read_file',false),'正在整理结果')
})

test('history folds tools into the matching reply without carrying arguments across turns', () => {
  const rows = history([{role:'user',content:'first'},
    {role:'assistant',tool_calls:[{function:{name:'read_file',arguments:'secret'}}]},
    {role:'tool',content:'private'}, {role:'assistant',content:'done'},
    {role:'user',content:'next'}, {role:'assistant',content:'ok'}])
  assert.deepEqual(rows[1].steps,['read_file'])
  assert.deepEqual(rows[3].steps,[])
  assert.doesNotMatch(JSON.stringify(rows),/secret|private/)
  assert.equal(regeneration(rows),'next')
})

test('only prepare the last complete pair, excluding commands, attachments and interrupted replies', () => {
  const prompt = {role:'user',content:'hello'}
  const reply = {role:'assistant',content:'hi'}
  for (const pair of [[reply], [prompt], [prompt,reply,prompt], [{...prompt,media:['input.pdf']},reply],
    [{...prompt,content:' /reset'},reply], [prompt,{...reply,outcome:'incomplete'}]]) {
    assert.equal(regeneration(history(pair)),undefined)
  }
})

test('structured approval details show the scope without exposing credentials', () => {
  const text = approvalText({operation:'script',environment:'native',sandbox_policy:'full_access',command:'test --token abc123'},['Bearer example'])
  assert.match(text,/执行环境：native/)
  assert.match(text,/full_access/)
  assert.doesNotMatch(text,/abc123|example/)
})

test('gateway uses hex-encoded subprotocol and not query tokens', () => {
  assert.equal(protocol('abc!'), 'blockcell-auth.61626321')
})

test('filter on agent, channel, and chat', () => {
  const event = {agent_id:'ops', channel:'ws', chat_id:'first'}
  assert.ok(visible(event, 'ops', 'first'))
  assert.ok(!visible(event, 'default', 'first'))
  assert.ok(!visible(event, 'ops', 'second'))
  assert.ok(!visible({...event, channel:'cli'}, 'ops', 'first'))
})

test('old answers and intermediate calls cannot resolve a disconnected turn', () => {
  const messages = [{role:'user', content:'old'}, {role:'assistant',content:'answer'},
    {role:'user',content:'new'}, {role:'assistant',content:'processing',tool_calls:[{}]},
    {role:'tool',content:'private'}]
  assert.equal(completed(messages.slice(0,2),2),false)
  assert.equal(completed(messages,2),false)
  assert.equal(completed([...messages,{role:'assistant',content:'…',outcome:'incomplete'}],2),false)
  assert.equal(completed([...messages,{role:'assistant',content:'final'}],2),true)
  assert.deepEqual(history(messages).map(item=>item.content),['old','answer','new'])
})
