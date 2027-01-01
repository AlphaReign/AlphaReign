import assert from 'node:assert/strict'
import { test } from 'node:test'

import { failedPiece, GoingOn } from './going-on.ts'

const plays = (g: GoingOn, from: number, seconds: number) => {
  for (let s = 1; s <= seconds; s++) assert.equal(g.look({ position: from + s, still: false, picture: true }), null)
  return from + seconds
}

test('no picture for 45 seconds is a failure, but not while it is paused', () => {
  const g = new GoingOn()
  g.starts()
  const none = { position: 0, still: false, picture: false }
  for (let s = 0; s < 100; s++) assert.equal(g.look({ ...none, still: true }), null)
  for (let s = 0; s < 44; s++) assert.equal(g.look(none), null)
  assert.equal(g.look(none), 'open')
  assert.equal(g.begun, false)
})

test('without a picture for 45 seconds because it is still arriving, the line was too slow', () => {
  const after45 = (come: (second: number) => number, buffered = false) => {
    const g = new GoingOn()
    g.starts()
    for (let s = 1; s < 45; s++) assert.equal(g.look({ position: 0, still: false, picture: false, arrived: come(s), buffered }), null)
    return g.look({ position: 0, still: false, picture: false, arrived: come(45), buffered })
  }
  assert.equal(after45((s) => s * 9000), 'stalled')
  assert.equal(after45((s) => Math.floor(s / 8) * 9000), 'stalled', 'a few bytes now and then')
  assert.equal(after45(() => 0), 'open')
  assert.equal(after45((s) => Math.min(s, 20) * 9000), 'open', 'nothing came any more')
  assert.equal(after45((s) => s * 9000, true), 'open', 'it is there, and shows nothing')
})

test('three stands within a minute, or one that does not end, are a stall', () => {
  const g = new GoingOn()
  g.starts()
  let at = plays(g, 0, 10)
  const stand = () => g.look({ position: at, still: false, picture: true })
  assert.equal(stand(), null)
  assert.equal(stand(), null, 'the same one still')
  at = plays(g, at, 5)
  assert.equal(stand(), null)
  at = plays(g, at, 5)
  assert.equal(stand(), 'stalled')

  // Far apart they are not.
  g.starts()
  at = 0
  for (let n = 0; n < 5; n++) {
    at = plays(g, at, 40)
    assert.equal(stand(), null)
  }
  for (let s = 0; s < 43; s++) assert.equal(stand(), null)
  assert.equal(stand(), 'stalled')
})

test('waiting after a jump is not a stand', () => {
  const g = new GoingOn()
  g.starts()
  let at = plays(g, 0, 5)
  for (let n = 0; n < 6; n++) {
    at += 300
    for (let s = 0; s < 4; s++) assert.equal(g.look({ position: at, still: s < 2, picture: false }), null)
    at = plays(g, at, 3)
  }
})

test('a lost connection is tried after 1, 3 and 10 seconds, and again after half a minute of playing', () => {
  const g = new GoingOn()
  const lost = () => {
    g.starts()
    return g.after('network')
  }
  assert.deepEqual([lost(), lost(), lost()], [{ wait: 1000 }, { wait: 3000 }, { wait: 10_000 }])
  assert.match((g.after('network') as { end: string }).end, /cannot be reached/)
  g.starts()
  plays(g, 0, 31)
  assert.deepEqual(g.after('network'), { wait: 1000 })
})

test('it never starts more than twelve times without a minute of playing', () => {
  const g = new GoingOn()
  const tries = () => {
    for (let n = 1; n < 100; n++) {
      g.starts()
      plays(g, 0, 20)
      if ('end' in g.after('decode')) return n
    }
    return 100
  }
  assert.equal(tries(), 12)
  g.anew()
  assert.equal(tries(), 12)
  g.anew()
  for (let n = 0; n < 11; n++) g.starts()
  plays(g, 0, 61)
  assert.deepEqual(g.after('decode'), { wait: 0 })
})

test('the answer to a piece says what failed', () => {
  assert.deepEqual([409, 500, 503, 404, 0, undefined].map(failedPiece), ['stalled', 'decode', 'network', 'network', 'network', 'network'])
})
