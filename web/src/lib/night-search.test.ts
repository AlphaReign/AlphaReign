import assert from 'node:assert/strict'
import { test } from 'node:test'

import type { Night, NightItem } from './api.ts'
import { byTitle, goneText, nightItemLabel, nightSummary, outcome } from './night-search.ts'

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
  ...more,
})
const night = (more: Partial<Night>): Night => ({ id: 1, startedAt: 1, finishedAt: 2, ended: 'done', planned: 3, looked: 2, found: 1, waits: 0, ...more })

test('says what was not reached only once the night is over', () => {
  assert.equal(outcome(item({}), false).label, 'Waiting')
  assert.equal(outcome(item({}), true).label, 'Not reached')
})

test('tells a missing episode from a file that stays as it is', () => {
  assert.deepEqual(outcome(item({ state: 'nothing', detail: 'None.' }), true), { label: 'Still missing', text: 'None.' })
  assert.equal(outcome(item({ state: 'nothing', why: 'dub' }), true).label, 'Nothing better')
})

test('gives the release and the reason when one was not taken', () => {
  assert.equal(outcome(item({ state: 'refused', release: 'A-ONE', detail: 'It is shorter.' }), true).text, 'A-ONE: It is shorter.')
})

test('names an episode and says how the night ended', () => {
  assert.equal(nightItemLabel(item({ name: 'First' })), 'S01E02 · First')
  assert.equal(nightSummary(night({})), '2 of 3 looked for, 1 found.')
  assert.ok(nightSummary(night({ ended: 'limits' })).includes('used up'))
  assert.ok(nightSummary(night({ planned: 0, looked: 0, found: 0 })).includes('Nothing was missing'))
})

test('says what waits for Go, by title, and what Go began', () => {
  assert.deepEqual(outcome(item({ state: 'waits', why: 'dub', release: 'A-ONE' }), true), { label: 'Waits for Go', text: 'A-ONE' })
  assert.ok(nightSummary(night({ waits: 1 })).endsWith('1 better file waits for Go.'))
  const titles = byTitle([item({ itemId: 1 }), item({ itemId: 2, titleId: 2, titleName: 'Another' }), item({ itemId: 3 })])
  assert.deepEqual(
    titles.map((t) => [t.titleName, t.items.map((i) => i.itemId)]),
    [
      ['Made Up Show', [1, 3]],
      ['Another', [2]],
    ],
  )
  assert.equal(goneText({ started: 1, later: 0 }), '1 file is on the way.')
  assert.equal(goneText({ started: 20, later: 3 }), '20 files are on the way. 3 more come in the nights after.')
})
