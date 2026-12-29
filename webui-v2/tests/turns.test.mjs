import test from 'node:test'
import assert from 'node:assert/strict'
import {buildSync} from 'esbuild'

const bundle = buildSync({entryPoints:['src/workspace.ts'],platform:'node',bundle:true,format:'cjs',write:false}).outputFiles[0].text
const storage = {getItem:()=>null,setItem(){},removeItem(){}}
const lib = {}
new Function('module','exports','window','location','sessionStorage','localStorage','document','requestAnimationFrame',bundle)(lib,{},globalThis,{origin:'http://localhost'},storage,storage,{hidden:false},callback=>callback())
function fixture() {
  const ws = new lib.exports.Workspace('default',()=>{})
  const sent = []
  ws.online = ws.ready = ws.supportsRuns = true
  ws.socket = {readyState:1,send:data=>sent.push(JSON.parse(data))}
  const chat = ws.current
  chat.run = {ticket:{web_run:'one'},accepted:true,answer:'',steps:[],approvals:[],before:0}
  const emit = data=>ws.receive({channel:'ws',agent_id:'default',chat_id:chat.id,web_run:'one',...data})
  return {ws,chat,emit,sent}
}
test('watching a desktop turn preserves the draft and queues against the observed id',async()=>{
  const {ws,chat,sent}=fixture()
  chat.run=undefined
  chat.draft='next'
  const run={id:'desktop:123',seq:3,question:'first',answer:'partial',stage:'正在回复',approvals:[],steps:[]}
  const frame={type:'conversation_snapshot',agent_id:'default',chat_id:chat.id,run}
  ws.receive(frame)
  ws.receive({...frame,run:{...run,seq:2,answer:'stale'}})
  ws.receive({...frame,agent_id:'other',run:null})
  assert.equal(chat.remote?.answer,'partial')
  assert.equal(chat.draft,'next')
  ws.stop()
  assert.equal(sent[0].run_id,run.id)
  await ws.send()
  assert.equal(chat.waitingFor,run.id)
  assert.equal(chat.queue.length,1)
})
test('coding team state survives resume and ignores stale or malformed updates',()=>{
  const {chat,emit} = fixture()
  const member={name:'parser',status:'running',round:1,tokens:120,tools:1,files:0}
  const coding_team={stage:'working',members:[member]}
  chat.run.detached=true
  emit({type:'web_status',status:'accepted',snapshot:{seq:4,answer:'',steps:[],stage:'运行中',coding_team}})
  assert.deepEqual(chat.run.coding_team,coding_team)
  const updated={stage:'reviewing',members:[{...member,round:2,status:'reported',files:1}]}
  emit({type:'coding_team',seq:5,coding_team:updated})
  emit({type:'coding_team',seq:4,coding_team})
  emit({type:'coding_team',seq:6,web_run:'other',coding_team})
  emit({type:'coding_team',seq:7,coding_team:{stage:'working',members:[{...member,files:-1}]}})
  assert.deepEqual(chat.run.coding_team,updated)
})
test('only successful lead plans replace the restored checklist',()=>{
  const {chat,emit} = fixture()
  const plan = [{step:'Inspect sources',status:'in_progress'}]
  emit({type:'web_status',status:'accepted',snapshot:{seq:1,answer:'',steps:[],stage:'运行中',plan}})
  assert.equal(chat.run.plan[0].title,'Inspect sources')
  const update = {type:'tool_call_result',tool:'update_plan',result:{steps:[{...plan[0],status:'completed'}]}}
  emit({...update,seq:2,is_error:true})
  assert.equal(chat.run.plan[0].status,'in_progress')
  emit({...update,seq:3,is_error:false,outcome:'succeeded'})
  assert.equal(chat.run.plan[0].status,'completed')
})
test('resume restores streamed state and ignores stale or duplicate deltas',()=>{
  const {chat,emit} = fixture()
  chat.run.detached = true
  emit({type:'web_status',status:'accepted',snapshot:{seq:4,answer:'first',steps:['read_file'],stage:'正在回复'}})
  emit({type:'token',seq:4,delta:'first'})
  emit({type:'token',seq:5,delta:' second'})
  emit({type:'message_done',web_run:'other'})
  assert.equal(chat.run?.answer,'first second')
  assert.deepEqual(chat.run.steps,['read_file'])
  emit({type:'confirm_request',request_id:'abc'})
  emit({type:'confirm_expired',request_id:'abc'})
  assert.match(chat.run.stage,/过期/)
})
test('remote active turn queues instead of submitting another run',async()=>{
  const {chat,ws,sent}=fixture()
  chat.run=undefined
  ws.receipts=[{id:'one',chat:chat.id,status:'accepted',created:1}]
  chat.draft='next'
  await ws.send()
  assert.equal(sent.length,0)
  assert.equal(chat.queue[0].question,'next')
  ws.editQueued(chat,0)
  assert.equal(chat.draft,'next')
  assert.equal(chat.waitingFor,undefined)
})
test('completed turns cannot be stopped while history is syncing',()=>{
  const {chat,ws,sent}=fixture()
  chat.run.completed=true
  ws.stop()
  assert.equal(sent.length,0)
})
test('a stream error does not release an accepted turn before its receipt',()=>{
  const {chat,emit}=fixture()
  emit({type:'error',message:'failed'})
  assert.equal(chat.run?.accepted,true)
})
test('only a completed receipt advances the queue and keeps newer drafts intact',async()=>{
  const {chat,ws,sent,emit}=fixture()
  chat.draft='next'
  await ws.send()
  chat.draft='unsent'
  emit({type:'message_done',content:'first'})
  ws.advance(chat)
  assert.equal(sent.length,0)
  ws.sync=async()=>{}
  emit({type:'web_status',status:'completed'})
  ws.finish(chat)
  ws.advance(chat)
  ws.advance(chat)
  assert.deepEqual(sent.map(row=>row.content),['next'])
  assert.equal(chat.draft,'unsent')
})
test('changed project cannot inherit queued work',async()=>{
  const {chat,ws,sent}=fixture()
  chat.draft='next'
  await ws.send()
  ws.finish(chat)
  chat.project='another'
  ws.advance(chat)
  assert.equal(sent.length,0)
  assert.equal(chat.paused,true)
})
test('rejection restores files and cancellation does not dispatch queued work',async()=>{
  const {chat,ws,sent,emit}=fixture()
  const file={name:'notes.txt'}
  Object.assign(chat.run,{accepted:false,question:'first',files:[file]})
  emit({type:'web_status',status:'busy'})
  assert.equal(chat.files[0],file)
  assert.equal(chat.draft,'first')
  chat.run={ticket:{web_run:'one'},accepted:true,steps:[],approvals:[]}
  await ws.send()
  ws.sync=async()=>{}
  emit({type:'web_status',status:'cancelled'})
  assert.equal(sent.length,0)
  assert.equal(chat.queue.length,1)
  assert.equal(chat.paused,true)
})
