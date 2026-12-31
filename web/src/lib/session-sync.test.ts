import assert from 'node:assert/strict'
import { test } from 'node:test'

import { QueryClient, QueryObserver } from '@tanstack/react-query'

import { sessionIdentity, shouldPurgeSessionCache, startSession } from './session-sync.ts'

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

test('who signs in is seen at once by the page that waits for it', async () => {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } })
  let signedIn = false
  const fetchMe = async () => ({ user: signedIn ? { id: 7 } : null })
  const gate = new QueryObserver(client, { queryKey: ['me'], queryFn: fetchMe, staleTime: Infinity })
  let seen: unknown
  const stop = gate.subscribe((result) => (seen = result.data))
  await gate.refetch()
  assert.deepEqual(seen, { user: null })
  client.setQueryData(['home'], 'of somebody else')
  signedIn = true
  await startSession(client, fetchMe)
  await new Promise((resolve) => setTimeout(resolve, 20))
  assert.deepEqual(seen, { user: { id: 7 } })
  assert.equal(client.getQueryData(['home']), undefined)
  stop()
  client.clear()
})
