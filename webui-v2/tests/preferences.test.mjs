import {test} from 'node:test'
import assert from 'node:assert/strict'
import {canSend, connectionType, modelOptions, resolveModel, agentOptions} from '../src/preferences.ts'

test('model override requires matching provider and model, explicit auto beats preference', () => {
  const first = {provider:'first',model:'shared'}, other = {provider:'other',model:'shared'}
  const options = modelOptions([first,other,first,{provider:'',model:'missing'}])
  assert.deepEqual(options,[first,other])
  assert.equal(resolveModel(options,first,undefined).model,first)
  assert.equal(resolveModel(options,first,other).model,other)
  assert.deepEqual(resolveModel(options,first,null),{model:undefined,missing:false})
  assert.equal(resolveModel([other],first,undefined).missing,true)
})

test('agent menu hides disabled entries and keeps names without extra configuration', () => {
  assert.deepEqual(agentOptions([{id:'ops',name:'运维',apiKey:'private'},{id:'off',enabled:false},{id:'ops'}]),
    [{id:'default',name:'默认助手'},{id:'ops',name:'运维'}])
})

test('keyboard respects composition, touch, line breaks and shortcut preference', () => {
  const enter = {key:'Enter',isComposing:false,shiftKey:false,ctrlKey:false,metaKey:false,altKey:false}
  assert.ok(canSend(enter,false,false))
  assert.ok(!canSend(enter,true,false))
  assert.ok(!canSend(enter,false,true))
  assert.ok(canSend({...enter,ctrlKey:true},true,true))
  for (const key of ['shiftKey','isComposing','altKey']) assert.ok(!canSend({...enter,metaKey:true,[key]:true},false,false))
})

test('connection information distinguishes loopback from remote plaintext', () => {
  assert.equal(connectionType('http://127.0.0.1:3218'),'local')
  assert.equal(connectionType('http://localhost.example'),'plain')
  assert.equal(connectionType('http://192.168.1.1'),'plain')
  assert.equal(connectionType('https://gateway.example'),'encrypted')
})
