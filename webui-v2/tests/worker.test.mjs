import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import {test} from 'node:test'
import {runInNewContext} from 'node:vm'

const script = readFileSync(new URL('../public/sw.js',import.meta.url),'utf8')

test('notification opens activity only in this deployment and never the legacy UI', async () => {
  const scope = 'https://work.example/v2/'
  const actions = []
  const windows = [{url:'https://work.example/',focus:() => assert.fail('focused legacy UI')}]
  let click
  const self = {
    registration:{scope},
    clients:{matchAll:async () => windows,openWindow:url => actions.push(url)},
    addEventListener(name,handler) {
      if (name === 'push') return
      assert.equal(name,'notificationclick')
      click = () => new Promise(resolve => handler({notification:{close:() => actions.push('close')},waitUntil:resolve}))
    },
  }
  runInNewContext(script,{self,URL})
  await click()
  windows.push({url:scope + '?from=home',focus:() => actions.push('focus'),postMessage:value => actions.push(value)})
  await click()
  assert.deepEqual(actions,['close',scope + '#activity','close','focus','blockcell:activity'])
})

test('push accepts only known task states and never renders server supplied text', async () => {
  const notices = []
  let push
  const self = {
    registration:{showNotification:(title,options) => notices.push([title,options])},
    addEventListener(name,handler) {
      if (name === 'push') push = value => handler({data:{json:()=>value},waitUntil:()=>{}})
    },
  }
  runInNewContext(script,{self,URL})
  const run = 'a'.repeat(32)
  for (const status of ['waiting','completed','failed','cancelled','unsupported']) push({status,run,body:'private text'})
  push({status:'failed',run:'private text'})
  assert.deepEqual(notices.map(([title]) => title),['BlockCell · 任务等待授权','BlockCell · 任务已完成','BlockCell · 任务执行失败'])
  assert.equal(new Set(notices.map(([,item]) => item.tag)).size,1)
  assert.ok(!JSON.stringify(notices).includes('private text'))
})
