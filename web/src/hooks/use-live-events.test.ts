import { test, mock } from 'node:test'
import assert from 'node:assert/strict'
import type { QueryClient } from '@tanstack/react-query'
import { refreshSoon } from './use-live-events.ts'

test('many events in a moment refresh each query once', () => {
  mock.timers.enable({ apis: ['setTimeout'] })
  const asked: string[] = []
  const client = { invalidateQueries: ({ queryKey }: { queryKey: string[] }) => asked.push(queryKey.join('/')) } as unknown as QueryClient
  // A busy line: thirty changes, each asking for the title and the downloads again.
  for (let i = 0; i < 30; i++) {
    refreshSoon(client, ['title'])
    refreshSoon(client, ['downloads'])
  }
  assert.deepEqual(asked, [], 'nothing is refreshed before the round ends')
  mock.timers.tick(1500)
  assert.deepEqual(asked.sort(), ['downloads', 'title'])
  // The next change starts a new round.
  refreshSoon(client, ['title'])
  mock.timers.tick(1500)
  assert.deepEqual(asked.sort(), ['downloads', 'title', 'title'])
  mock.timers.reset()
})
