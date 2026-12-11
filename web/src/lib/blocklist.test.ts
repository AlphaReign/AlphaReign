import { test } from 'node:test'
import assert from 'node:assert/strict'
import { clearChoice } from './blocklist.ts'

test('clear takes off what the filters show, and everything only when nothing is filtered', () => {
  assert.deepEqual(clearChoice('all', ''), { all: true })
  assert.deepEqual(clearChoice('torrent', ''), { protocol: 'torrent', reason: undefined })
  assert.deepEqual(clearChoice('all', 'no peer answered'), { protocol: undefined, reason: 'no peer answered' })
  assert.deepEqual(clearChoice('usenet', 'the release is incomplete'), { protocol: 'usenet', reason: 'the release is incomplete' })
})
