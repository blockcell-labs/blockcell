import test from 'node:test'
import assert from 'node:assert/strict'
import {groupSessions,latestMatch,projectSessions,syncDelay,trimHistory,deferPoll} from '../src/library.ts'

test('release oldest idle history while preserving metadata and protected sessions', () => {
  const chat = lastVisit => ({lastVisit,entry:{},loaded:'saved',items:['message'],start:42,generation:'g',files:[],title:'标题',total:43})
  const current = chat(0)
  const protectedChats = [{run:{}},{draft:'draft'},{files:[{}]},{loading:true},{uploading:true},{removing:true},{retrying:true},{error:'error'},{result:'retry'},{entry:undefined},{loaded:''}].map(fields => ({...chat(0),...fields}))
  const idle = Array.from({length:10},(_,index) => chat(index+1))
  trimHistory([current,...protectedChats,...idle.slice().reverse()],current)
  for (const item of [current,...protectedChats,...idle.slice(2)]) assert.deepEqual(item.items,['message'])
  for (const item of idle.slice(0,2)) {
    assert.deepEqual(item.items,[])
    assert.equal(item.loaded,'')
    assert.equal(item.start,0)
    assert.equal(item.generation,'')
    assert.equal(item.total,43)
    assert.equal(item.cachedTitle,'标题')
  }
})

test('another tab only defers idle polls for a bounded time', () => {
  assert.equal(deferPoll(60000,10000,60000),true)
  assert.equal(deferPoll(15000,10000,60000),false)
  assert.equal(deferPoll(2500,10000,60000),false)
  assert.equal(deferPoll(60000,45000,60000),false)
  assert.equal(deferPoll(60000,10000,180000),false)
})

test('project index preserves recency and excludes ordinary conversations', () => {
  const chats = [{project:'b'}, {}, {project:'a'}, {project:'b'}]
  assert.deepEqual([...projectSessions(chats)], [['b',[chats[0],chats[3]]],['a',[chats[2]]]])
})

test('only idle background tabs slow down; detached runs retain fast reconciliation', () => {
  assert.equal(syncDelay(false,[],[]),15000)
  assert.equal(syncDelay(false,[],[],true),45000)
  assert.equal(syncDelay(false,[{run:{detached:true}}],[],true),2500)
  assert.equal(syncDelay(true,[],[]),60000)
  assert.equal(syncDelay(true,[{run:{}}],[]),15000)
  assert.equal(syncDelay(true,[],[{status:'waiting'}]),15000)
  assert.equal(syncDelay(true,[],[{status:'accepted'}]),15000)
  assert.equal(syncDelay(true,[{run:{detached:true}}],[]),2500)
})

test('calendar groups cross year boundaries and keep pinned and archived separate', () => {
  const rows = [1,2,3,7,8,9].map(days => ({id:String(days),time:new Date(2026,0,3-days,23).getTime()}))
  const flags = new Map([['9','pinned'],['3','archived']])
  const groups = groupSessions(rows,flags,new Date(2026,0,2,23,30))
  assert.deepEqual(groups.map(([label,items]) => [label,items.map(item => item.id)]),[
    ['置顶',['9']],['今天',['1']],['昨天',['2']],['近七天',['7']],['更早',['8']]])
})

test('locate the newest case-insensitive message hit without matching unrelated text', () => {
  const messages = [{content:'FIRST'},{content:'我的 First 份报告'},{content:'other'}]
  assert.equal(latestMatch(messages,' first '),1)
  assert.equal(latestMatch(messages,'missing'),-1)
  assert.equal(latestMatch(messages,' '),-1)
})
