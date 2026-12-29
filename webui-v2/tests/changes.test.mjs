import {test} from 'node:test'
import assert from 'node:assert/strict'
import {lineDiff} from '../src/changes.ts'
import {toolsUsed} from '../src/session.ts'

test('diff keeps unchanged lines and handles creation and trailing newline', () => {
  assert.deepEqual(lineDiff('first\nold\nlast', 'first\nnew\nlast'), [' first','-old','+new',' last'])
  assert.deepEqual(lineDiff(null,'one\ntwo\n'), ['+one','+two'])
  assert.deepEqual(lineDiff('a','a\n'), ['-a','+a'])
  assert.equal(lineDiff('x\n'.repeat(5000),'y\n'.repeat(5000)), null)
})

test('execution history lists tool names without tool inputs or outputs', () => {
  assert.deepEqual(toolsUsed([{role:'assistant',tool_calls:[{function:{name:'edit_file',arguments:'secret'}}]},
    {role:'tool',content:'private'}, {role:'assistant',tool_calls:[{name:'read_file'}]}]), ['edit_file','read_file'])
})
