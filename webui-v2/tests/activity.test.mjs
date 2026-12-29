import {test} from 'node:test'
import assert from 'node:assert/strict'
import {groupActivity, fingerprint, retryText, taskAlert} from '../src/activity.ts'

test('only new background task transitions notify, never history, cancellation or repeats', () => {
  assert.equal(taskAlert(undefined,'completed',true), undefined)
  assert.equal(taskAlert('accepted','waiting',false), undefined)
  assert.equal(taskAlert('accepted','waiting',true), '任务等待授权')
  assert.equal(taskAlert('waiting','waiting',true), undefined)
  assert.equal(taskAlert('waiting','accepted',true), undefined)
  assert.equal(taskAlert('accepted','cancelled',true), undefined)
  assert.equal(taskAlert('accepted','completed',true), '任务已完成')
  assert.equal(taskAlert('waiting','failed',true), '任务执行失败')
  assert.equal(taskAlert('accepted','interrupted',true), '任务已中断')
  assert.equal(taskAlert('completed','failed',true), undefined)
})

test('one row per run, approvals first and terminal results never appear as live', () => {
  const rows = ['accepted','waiting','interrupted','completed','cancelled','failed'].map((status,index) => ({id:String(index),chat:'chat',status,created:index}))
  const groups = groupActivity(rows, [{...rows[0],status:'waiting'},rows[1],{...rows[3],status:'accepted'}])
  assert.deepEqual(groups.waiting.map(item => item.id), ['1','0'])
  assert.equal(groups.running.length, 0)
  assert.deepEqual(groups.ended.map(item => item.id), ['5','4','3','2'])
})

test('retry only restores the exact failed instruction, never a later turn', async () => {
  const digest = await fingerprint('turn', 'first')
  assert.ok(digest)
  assert.equal(await retryText('turn',digest,['first','second']), 'first')
  assert.equal(await retryText('turn',digest,['second']), undefined)
  assert.equal(await retryText('other',digest,['first']), undefined)
  assert.equal(await retryText('turn','',['first']), undefined)
})
