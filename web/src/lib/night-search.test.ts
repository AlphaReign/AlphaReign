import assert from 'node:assert/strict'
import { test } from 'node:test'

import type { KeptFile, Night, NightItem } from './api.ts'
import { byTitle, failedLines, nightItemLabel, nightSummary, outcome, putBackText, shownItems, whyLabel } from './night-search.ts'

const item = (more: Partial<NightItem>): NightItem => ({
  itemId: 1,
  titleId: 1,
  titleName: 'Made Up Show',
  kind: 'episode',
  season: 1,
  episode: 2,
  name: null,
  why: 'missing',
  state: 'planned',
  detail: null,
  release: null,
  goodEnough: false,
  failed: [],
  ...more,
})
const night = (more: Partial<Night>): Night => ({ id: 1, startedAt: 1, finishedAt: 2, ended: 'done', planned: 3, looked: 2, found: 1, notReached: 0, failed: 0, most: 60, mostWhy: 'files', ...more })

test('says what was not reached only once the night is over', () => {
  assert.equal(outcome(item({}), false).label, 'Waiting')
  assert.equal(outcome(item({}), true).label, 'Not reached')
})

test('lists what was not reached only when it is missing or lacks the dub', () => {
  const rows = [item({}), item({ why: 'dub', state: 'not_reached' }), item({ why: 'quality' }), item({ why: 'group', state: 'not_reached' }), item({ why: 'quality', state: 'nothing' })]
  assert.deepEqual(shownItems(rows), [rows[0], rows[1], rows[4]])
})

test('tells a missing episode from a file that stays as it is', () => {
  assert.deepEqual(outcome(item({ state: 'nothing', detail: 'None.' }), true), { label: 'Still missing', text: 'None.' })
  assert.equal(outcome(item({ state: 'nothing', why: 'dub' }), true).label, 'Nothing better')
})

test('gives the release and the reason when one was not taken', () => {
  assert.equal(outcome(item({ state: 'refused', release: 'A-ONE', detail: 'It is shorter.' }), true).text, 'A-ONE: It is shorter.')
})

test('gives the reason when the codec decided', () => {
  const row = item({ state: 'coming', why: 'codec', release: 'A-ONE', detail: 'It has the dub in H.265.' })
  assert.deepEqual(outcome(row, true), { label: 'Coming', text: 'A-ONE: It has the dub in H.265.' })
  assert.equal(outcome({ ...row, state: 'here' }, true).text, 'A-ONE: It has the dub in H.265.')
  assert.equal(whyLabel('codec'), 'Dub in AV1')
  assert.equal(whyLabel('reported'), 'Reported')
})

test('says what failed before, and what came instead', () => {
  const row = item({ state: 'coming', why: 'quality', release: 'B-TWO', failed: [{ release: 'A-ONE', why: 'It is broken.' }, { release: 'C-ONE', why: '' }] })
  assert.deepEqual(failedLines(row), ['Failed: A-ONE: It is broken.', 'Failed: C-ONE'])
  assert.deepEqual(outcome(row, true), { label: 'Coming', text: 'B-TWO' })
  assert.equal(shownItems([{ ...row, state: 'planned' }]).length, 1)
  assert.equal(nightSummary(night({ failed: 1 })), '2 of 3 looked for, 1 found. 1 download failed.')
})

test('says when the disk or the hours had room for fewer files', () => {
  assert.ok(nightSummary(night({ most: 1, mostWhy: 'room' })).endsWith('The free room on the disk was enough for 1 better file.'))
  assert.ok(nightSummary(night({ most: 12, mostWhy: 'time' })).endsWith('Its hours were enough for 12 better files.'))
  assert.equal(nightSummary(night({ most: null, mostWhy: null })), '2 of 3 looked for, 1 found.')
})

test('names an episode and says how the night ended', () => {
  assert.equal(nightItemLabel(item({ name: 'First' })), 'S01E02 · First')
  assert.equal(nightSummary(night({})), '2 of 3 looked for, 1 found.')
  assert.equal(
    nightSummary(night({ ended: 'limits', planned: 90, notReached: 88 })),
    '2 of 90 looked for, 1 found. It ended because the indexers reached their limit for a night: 88 were not reached and are next in line.',
  )
  assert.ok(nightSummary(night({ ended: 'time', notReached: 1 })).endsWith('six hours: 1 was not reached and is next in line.'))
  assert.equal(outcome(item({ state: 'not_reached' }), false).label, 'Not reached')
  assert.ok(nightSummary(night({ planned: 0, looked: 0, found: 0 })).includes('Nothing was missing'))
})

test('lists the old files by title, the episodes in order, and says what putting back did', () => {
  const kept = (itemId: number, titleId: number, episode: number) => ({ itemId, titleId, titleName: `Title ${titleId}`, season: 1, episode }) as KeptFile
  assert.deepEqual(
    byTitle([kept(3, 1, 3), kept(9, 2, 1), kept(1, 1, 1)]).map((t) => [t.titleName, t.files.map((f) => f.itemId)]),
    [
      ['Title 1', [1, 3]],
      ['Title 2', [9]],
    ],
  )
  assert.equal(putBackText({ putBack: 1, failed: [], undone: false }), 'The old file is back. Nothing better is looked for.')
  assert.equal(putBackText({ putBack: 2, failed: [{ why: 'It is gone.' }], undone: false }), '2 old files are back. 1 could not be put back: It is gone.')
  assert.ok(putBackText({ putBack: 1, failed: [], undone: true }).startsWith('The newer file'))
})
