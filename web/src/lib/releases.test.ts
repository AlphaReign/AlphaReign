import { test } from 'node:test'
import assert from 'node:assert/strict'
import { foundLine } from './releases.ts'

test('the releases of a movie are not called those of an episode', () => {
  assert.equal(foundLine('movie', 8, 3), '8 found for this movie, 3 allowed by the quality profile and rules.')
  assert.equal(foundLine('episode', 1, 0), '1 found for this episode, 0 allowed by the quality profile and rules.')
})
