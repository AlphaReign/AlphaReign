import assert from 'node:assert/strict'
import { test } from 'node:test'

import { chapterStarts, clock, fit, partAt, pictureAt, type Previews, spoken } from './player-bar.ts'

const previews: Previews = { url: '/{n}.jpg', interval: 10, count: 250, width: 320, height: 180, columns: 10, rows: 10 }

test('times are short on the bar and whole for a screen reader', () => {
  assert.equal(clock(754.9), '12:34')
  assert.equal(clock(4354), '1:12:34')
  assert.equal(clock(5, true), '0:00:05')
  assert.equal(clock(Number.NaN), '0:00')
  assert.equal(spoken(4354), '1 hour 12 minutes 34 seconds')
  assert.equal(spoken(3601), '1 hour 1 second')
  assert.equal(spoken(0), '0 seconds')
})

test('a moment has its place on a sheet, and the last picture stands for what comes after it', () => {
  assert.deepEqual(pictureAt(previews, 0), { sheet: 0, x: 0, y: 0 })
  assert.deepEqual(pictureAt(previews, 129.9), { sheet: 0, x: 640, y: 180 })
  assert.deepEqual(pictureAt(previews, 1000), { sheet: 1, x: 0, y: 0 })
  assert.deepEqual(pictureAt(previews, 99999), { sheet: 2, x: 9 * 320, y: 4 * 180 })
  assert.deepEqual(pictureAt(previews, -5), { sheet: 0, x: 0, y: 0 })
  assert.equal(fit(previews, 160, 400), 0.5)
})

test('chapters and parts to skip are named once', () => {
  const chapters = [
    { start: 0, end: 60, title: 'Intro' },
    { start: 60, end: 300, title: null },
    { start: 300, end: 600, title: 'The harbour' },
  ]
  const marks = [
    { kind: 'intro' as const, start: 0, end: 60, to: 60, source: 'chapters' },
    { kind: 'credits' as const, start: 550, end: 600, to: null, source: 'sound' },
  ]
  assert.equal(partAt(10, chapters, marks), 'Intro')
  assert.equal(partAt(70, chapters, marks), 'Chapter 2')
  assert.equal(partAt(560, chapters, marks), 'Credits · The harbour')
  assert.equal(partAt(10, [], []), '')
  assert.deepEqual(chapterStarts(chapters, 600), [60, 300])
})
