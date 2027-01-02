import assert from 'node:assert/strict'
import { test } from 'node:test'
import type { AppInTheWay, TakeoverGo } from './api.ts'
import {
  cannotGoText,
  folderText,
  goButton,
  goText,
  howToLetGo,
  inTheWayText,
  isAtWork,
  mayStayText,
  mustLetGo,
  oneFirst,
  openText,
  progress,
  stateName,
} from './takeover-go.ts'

const go = (more: Partial<TakeoverGo>): TakeoverGo => ({
  id: 1,
  listId: 2,
  onlyFor: null,
  state: 'going',
  step: null,
  why: null,
  waitsForApps: [],
  createdAt: 1,
  finishedAt: null,
  titles: {},
  renamed: 0,
  ...more,
})
const app = (more: Partial<AppInTheWay>): AppInTheWay => ({ sourceId: 1, name: 'Radarr', kind: 'radarr', answers: true, titles: 1, some: ['One'], ...more })

test('the button names no number before it is known', () => {
  assert.equal(goButton({ failed: false }), 'Looking at what there is to do')
  assert.equal(goButton({ failed: true }), 'Go')
  assert.equal(goButton({ titles: 1, failed: false }), 'Go for 1 title')
  assert.equal(goButton({ titles: 0, failed: false }), 'Go for 0 titles')
})

test('who lets files stay outside reads how many that are', () => {
  assert.equal(mayStayText({ kind: 'unseen', many: 1234 }), `All ${(1234).toLocaleString()} may stay outside the media folder`)
  assert.equal(mayStayText({ kind: 'files', many: 1 }), 'It may stay as it is')
  assert.equal(mayStayText({ kind: 'people', many: 2 }), 'It may stay so')
})

test('progress counts what is through, also what was held back', () => {
  assert.deepEqual(progress(go({ titles: { free: 3, held: 1, moving: 1, waits: 5 } })), { through: 4, all: 10, percent: 40 })
  assert.deepEqual(progress(go({})), { through: 0, all: 0, percent: 0 })
})

test('a Go says where it is, and why it waits', () => {
  assert.equal(goText(go({ step: 'Made Up Film', titles: { free: 1, moving: 1, waits: 2 } })), '1 of 4 titles moved, now Made Up Film.')
  assert.match(goText(go({ titles: { free: 4 } })), /what is missing is asked for/)
  assert.equal(goText(go({ why: 'Radarr does not answer.', titles: { waits: 2 } })), 'Radarr does not answer.')
  assert.equal(goText(go({ state: 'paused', why: 'The disk is full.', titles: { free: 1, waits: 1 } })), 'Paused after 1 of 2 titles. The disk is full.')
  assert.equal(goText(go({ state: 'done', titles: { done: 7, held: 2, undone: 1 } })), '7 titles taken over, 2 held back, 1 undone.')
  assert.equal(goText(go({ state: 'stopped', titles: { done: 1, left: 9 } })), '1 title taken over, 9 not begun. It was stopped.')
  assert.equal(goText(go({ state: 'done', titles: { undoing: 1, done: 4 } })), '1 title gets its old names back.')
})

test('it is at work until the last title is through, also after a stop', () => {
  assert.equal(isAtWork(go({ titles: { waits: 1 } })), true)
  assert.equal(isAtWork(go({ state: 'paused', titles: { waits: 1 } })), false)
  assert.equal(isAtWork(go({ state: 'done', titles: { done: 1, undoing: 1 } })), true)
  assert.equal(isAtWork(go({ state: 'done', titles: { done: 1, undone: 1, held: 1 } })), false)
  assert.equal(isAtWork(null), false)
})

test('an old app that still looks after titles has to let go, and one that is off needs a word', () => {
  assert.match(inTheWayText(app({ titles: 7, some: ['One', 'Two'] })), /still looks after 7 titles: One, Two and 5 more/)
  assert.match(inTheWayText(app({ answers: false, titles: 3, some: [] })), /does not answer.*Is it switched off/)
  const apps = [app({}), app({ sourceId: 2, answers: false })]
  assert.deepEqual(
    mustLetGo(apps, [1, 2]).map((one) => one.sourceId),
    [1],
  )
  assert.equal(mustLetGo(apps, []).length, 2)
  assert.match(howToLetGo('sonarr').join(' '), /Select Series.*Unmonitored.*Do not press Delete/)
  assert.match(howToLetGo('radarr').join(' '), /Edit Movies.*Select All.*Unmonitored/)
})

test('a media server is told which folder it must have, and never to go', () => {
  const folder = { library: 'Films', folder: 'Films', theirs: 'Movies', reads: ['/data/Films'], fits: true }
  assert.match(folderText({ name: 'Den' }, folder), /That is right/)
  assert.match(folderText({ name: 'Den' }, { ...folder, reads: ['/old'], fits: false }), /Add the folder Films/)
  assert.match(folderText({ name: 'Den' }, { ...folder, theirs: null, reads: [], fits: false }), /No library there/)
})

test('the report says what is open, and what it waits for', () => {
  assert.equal(openText({ what: 'renamed', planned: 4, done: 4 }), '')
  assert.equal(openText({ what: 'fetched', planned: 4, done: 1 }), '3 still looked for')
  assert.equal(stateName('held'), 'Held back')
})

test('one title first is said only before a Go for many, and only until one was taken over', () => {
  assert.match(oneFirst([], 40)!, /single title first/)
  assert.equal(oneFirst([], 1), null)
  assert.match(oneFirst([{ titles: { undone: 1, held: 2 } }], 40)!, /single title first/)
  assert.equal(oneFirst([{ titles: { done: 1 } }], 40), null)
})

test('a title of a list says why the Go is not offered for it', () => {
  assert.equal(cannotGoText({ now: 'waits' }), null)
  assert.match(cannotGoText({ now: 'undone' })!, /undone since this list was made\. Make the list again/)
  assert.match(cannotGoText({ now: 'over' })!, /taken over/)
})
