import assert from 'node:assert/strict'
import { test } from 'node:test'

import { type Mark, type SkipChoices, Skipper, skippedWords } from './skipping.ts'

const mark = (kind: Mark['kind'], start: number, end: number, to: number | null = end): Mark => ({ kind, start, end, to, source: 'sound' })
const MARKS = [mark('recap', 0, 60), mark('intro', 60, 150), mark('credits', 1300, 1400, null)]

/** Plays from one place to another and follows every jump. Says what was skipped and offered. */
function play(s: Skipper, from: number, to: number, choices: SkipChoices, hasNext = true, marks = MARKS) {
  const seen: string[] = []
  const note = (word: string) => seen.at(-1) !== word && seen.push(word)
  for (let at = from; at < to; at += 0.25) {
    const { jump, offer, upNext } = s.look(at, marks, choices, hasNext)
    if (jump) {
      note(`skip ${jump.kind}`)
      if (jump.to === null) break
      at = jump.to - 0.25
    } else if (offer) note(`offer ${offer.kind}`)
    else if (upNext) note('up next')
  }
  return seen
}

test('asks for each, and the credits are Up next', () => {
  assert.deepEqual(play(new Skipper(), 0, 1400, {}), ['offer recap', 'offer intro', 'up next'])
  assert.deepEqual(play(new Skipper(), 0, 1400, {}, false), ['offer recap', 'offer intro'], 'nothing follows the credits')
  assert.deepEqual(play(new Skipper(), 0, 1400, { recap: 'never', intro: 'never', credits: 'never' }), [])
})

test('always skips by itself, and marks that touch go in one', () => {
  const all: SkipChoices = { recap: 'always', intro: 'always', credits: 'always' }
  assert.deepEqual(play(new Skipper(), 0, 1400, all), ['skip recap', 'skip intro', 'skip credits'])
  assert.deepEqual(play(new Skipper(), 0, 1400, all, false), ['skip recap', 'skip intro'])
  assert.deepEqual(play(new Skipper(), 0, 1400, { intro: 'always' }), ['offer recap', 'skip intro', 'up next'])
})

test('each is skipped once, and never where the person went by hand', () => {
  const s = new Skipper()
  assert.deepEqual(play(s, 0, 200, { recap: 'always', intro: 'always' }), ['skip recap', 'skip intro'])
  assert.deepEqual(play(s, 61, 200, { recap: 'always', intro: 'always' }), ['offer intro'], 'went back into it')
  assert.deepEqual(play(s, 0, 200, { recap: 'always', intro: 'always' }), ['offer recap', 'offer intro'], 'and to the beginning')
  assert.deepEqual(play(new Skipper(), 90, 200, { intro: 'always' }), ['offer intro'], 'playing goes on inside it')
  assert.deepEqual(play(new Skipper(), 1300, 1400, { credits: 'always' }), ['up next'], 'back to the credits from the next episode')
})

test('a scene after the credits', () => {
  const marks = [mark('credits', 1200, 1300, 1300)]
  assert.deepEqual(play(new Skipper(), 1100, 1400, {}, true, marks), ['offer credits'])
  assert.deepEqual(play(new Skipper(), 1100, 1400, { credits: 'always' }, false, marks), ['skip credits'])
})

test('says what was skipped', () => {
  assert.equal(skippedWords(['intro']), 'Intro skipped')
  assert.equal(skippedWords(['recap', 'intro']), 'Recap and intro skipped')
})
