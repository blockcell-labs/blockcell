import test from 'node:test'
import assert from 'node:assert/strict'
import {mobileViewport,swipeClosed} from '../src/mobile.ts'

test('visual viewport follows keyboard and pan without interfering with pinch zoom', () => {
  assert.deepEqual(mobileViewport(780,{height:390,offsetTop:54,scale:1}),{height:390,top:54,compact:true})
  assert.deepEqual(mobileViewport(480,{height:480,offsetTop:-3,scale:1}),{height:480,top:0,compact:false})
  assert.equal(mobileViewport(780,{height:330,offsetTop:65,scale:2}),null)
  assert.equal(mobileViewport(780,undefined),null)
})

test('a keyboard can shrink innerHeight before the layout viewport finishes panning', () => {
  const keyboard = {height:350,offsetTop:186,scale:1}
  assert.deepEqual(mobileViewport(350,keyboard,780),{height:350,top:186,compact:true})
  assert.deepEqual(mobileViewport(350,keyboard,350),{height:350,top:186,compact:true})
  assert.deepEqual(mobileViewport(780,{...keyboard,height:780,offsetTop:0},780),{height:780,top:0,compact:false})
})

test('only deliberate left swipes close navigation', () => {
  assert.equal(swipeClosed(-85,12),true)
  for (const [horizontal,vertical] of [[-38,1],[90,2],[-80,90],[-75,-70]]) {
    assert.equal(swipeClosed(horizontal,vertical),false)
  }
})
