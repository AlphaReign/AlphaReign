import assert from 'node:assert/strict'
import { test } from 'node:test'

import { sessionIdentity, shouldPurgeSessionCache } from './session-sync.ts'

test('formats session identity from user id and child flag', () => {
  assert.equal(sessionIdentity(null), null)
  assert.equal(sessionIdentity(undefined), null)
  assert.equal(sessionIdentity({ id: 7 }), '7:false')
  assert.equal(sessionIdentity({ id: 7, child: false }), '7:false')
  assert.equal(sessionIdentity({ id: 7, child: true }), '7:true')
})

test('purges cache when identity changes between profiles or to null, but not on initial load', () => {
  assert.equal(shouldPurgeSessionCache(null, null), false)
  assert.equal(shouldPurgeSessionCache(null, '1:false'), false)
  assert.equal(shouldPurgeSessionCache('1:false', '1:false'), false)
  assert.equal(shouldPurgeSessionCache('1:false', '1:true'), true)
  assert.equal(shouldPurgeSessionCache('1:true', '1:false'), true)
  assert.equal(shouldPurgeSessionCache('1:false', '2:false'), true)
  assert.equal(shouldPurgeSessionCache('1:false', null), true)
})
