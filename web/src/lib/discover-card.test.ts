import { test } from 'node:test'
import assert from 'node:assert/strict'
import { cardActions, markAdded } from './discover-card.ts'
import type { SearchResult } from './api.ts'

function card(tmdbId: number, titleId: number | null = null): SearchResult {
  return { kind: 'movie', tmdbId, name: `Made Up Film ${tmdbId}`, year: 2020, overview: null, posterPath: null, rating: null, titleId, state: null }
}

test('a card not in the library offers Request, and Add to an admin', () => {
  assert.deepEqual(cardActions({ titleId: null, state: null }, true), { view: null, request: true, add: true })
  assert.deepEqual(cardActions({ titleId: null, state: null }, false), { view: null, request: true, add: false })
})

test('a card in the library offers View, and Request only while a request is possible', () => {
  assert.deepEqual(cardActions({ titleId: 7, state: 'downloading' }, true), { view: '/titles/7', request: false, add: false })
  assert.deepEqual(cardActions({ titleId: 7, state: 'on_disk' }, false), { view: '/titles/7', request: false, add: false })
  for (const state of ['not_on_disk', 'deleted', 'unavailable'] as const) {
    assert.deepEqual(cardActions({ titleId: 7, state }, true), { view: '/titles/7', request: true, add: false }, state)
  }
})

test('an added card is marked in place, and nothing else changes', () => {
  const data = {
    pages: [
      { results: [card(1), card(2)], configured: true },
      { results: [card(3)], configured: true },
    ],
    pageParams: [1, 2],
  }
  const next = markAdded(data, 'movie', 3, 42)
  assert.equal(next?.pages[1].results[0].titleId, 42)
  assert.equal(next?.pages[1].results[0].state, 'not_on_disk')
  assert.deepEqual(next?.pages[0].results, data.pages[0].results)
  assert.deepEqual(next?.pageParams, [1, 2])
  // Another kind with the same TMDB number is another title.
  assert.equal(markAdded(data, 'series', 3, 42), data)
  assert.equal(markAdded(undefined, 'movie', 3, 42), undefined)
})

test('what was asked for already is not asked for again', () => {
  for (const status of ['requested', 'waiting'] as const) {
    assert.equal(cardActions({ titleId: 7, state: 'not_on_disk', status }, false).request, false, status)
  }
  assert.equal(cardActions({ titleId: 7, state: 'not_on_disk', status: 'none' }, false).request, true)
})
