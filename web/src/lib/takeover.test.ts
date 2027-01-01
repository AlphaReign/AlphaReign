import assert from 'node:assert/strict'
import { test } from 'node:test'

import type { TakeoverCount, TakeoverRun } from './api.ts'
import { byShown, isGoing, runText, tally, tallyText, wasBegun } from './takeover.ts'

const count = (more: Partial<TakeoverCount>): TakeoverCount => ({ part: 'file', plan: 'take', result: null, shown: 'Films', lines: 1, bytes: 0, ...more })
const run = (more: Partial<TakeoverRun>): TakeoverRun => ({
  id: 1,
  state: 'previewed',
  sources: { apps: [], servers: [] },
  createdAt: 1,
  previewedAt: 2,
  finishedAt: null,
  step: null,
  error: null,
  counts: [],
  ...more,
})

test('a part is counted in a few words, before and after the import', () => {
  const plan = [count({ lines: 12, bytes: 500 }), count({ plan: 'here', lines: 3, bytes: 90 }), count({ plan: 'skip', lines: 1 })]
  assert.equal(tally(plan).bytes, 500)
  assert.equal(tallyText(tally(plan), false), '12 come in, 3 here already, 1 left out')
  const going = [count({ result: 'done', lines: 4 }), count({ result: 'skipped', lines: 2 }), count({ lines: 6 })]
  assert.equal(tallyText(tally(going), true), '4 came in, 6 still to come, 2 could not be taken')
  assert.equal(tallyText(tally([]), false), 'none')
})

test('files are shown by library and marks by person', () => {
  const groups = byShown([count({ shown: 'Shows', lines: 2 }), count({ shown: 'Films' }), count({ shown: 'Shows', plan: 'here', lines: 5 })])
  assert.deepEqual(
    groups.map(({ shown, sum }) => [shown, sum.open, sum.here]),
    [
      ['Films', 1, 0],
      ['Shows', 2, 5],
    ],
  )
})

test('a second preview with nothing new says so', () => {
  assert.match(runText(run({ counts: [count({ plan: 'here', lines: 40 })] })), /^Nothing to bring in/)
  assert.match(runText(run({ counts: [count({})] })), /Nothing is imported yet/)
})

test('an import that was stopped says how much is left', () => {
  const stopped = run({ state: 'stopped', counts: [count({ result: 'done', lines: 3 }), count({ lines: 7 })] })
  assert.match(runText(stopped), /7 of 10 still to do/)
  assert.ok(wasBegun(stopped) && !isGoing(stopped))
  assert.ok(!wasBegun(run({})) && isGoing(run({ state: 'previewing' })))
  assert.match(runText(run({ state: 'done', counts: [count({ result: 'skipped', lines: 2 })] })), /2 could not be taken/)
})
