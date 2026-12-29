import test from 'node:test'
import assert from 'node:assert/strict'
import {collectOutputs, decodeText, isHtml} from '../src/outputs.ts'

test('newest assistant outputs first, deduplicate paths but not same-name files', () => {
  const outputs = collectOutputs([
    {role:'user',media:['private.txt'],content:'```html\nuser\n```'},
    {role:'assistant',media:['a/demo.html','b/demo.html'],content:''},
    {role:'assistant',media:['a/demo.html'],content:'```html\n<h1>结果</h1>\n```\n```js\nincomplete'},
  ])
  assert.deepEqual(outputs.map(item => item.path), ['a/demo.html','代码片段-1.html','b/demo.html'])
  assert.equal(outputs[1].text, '<h1>结果</h1>\n')
  assert.equal(isHtml('reports/Page.HTM'), true)
  assert.equal(isHtml('index.html.txt'), false)
})

test('fences preserve nested backticks, skip unfinished and unrecognized snippets', () => {
  const outputs = collectOutputs([{role:'assistant',content:'````ts\r\n```\r\n````\r\n```unknown\na\n```\n```html\nx'}])
  assert.deepEqual(outputs.map(item => item.text), ['```\r\n'])
})

test('preview only accepts bounded UTF-8 text', () => {
  assert.equal(decodeText(new TextEncoder().encode('你好')), '你好')
  for (const data of [Uint8Array.of(0), Uint8Array.of(255),new Uint8Array(524289)]) assert.throws(() => decodeText(data))
})
