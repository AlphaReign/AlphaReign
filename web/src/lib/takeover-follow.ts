import type { QueryClient } from '@tanstack/react-query'
import type { TakeoverGo, TakeoverList } from './api.ts'
import { isAtWork } from './takeover-go.ts'

/** What the page for moving over shows of the takeover. Its message from the server refreshes all of it. */
export const TAKEOVER_QUERIES: string[][] = [['takeover'], ['takeover-list'], ['takeover-go'], ['takeover-go-titles'], ['takeover-done'], ['import-sources']]

interface Shown {
  takeover: { run: { id: number; state: string } | null }
  'takeover-list': { list: Pick<TakeoverList, 'id'> | null; newest: Pick<TakeoverList, 'id' | 'state'> | null }
  'takeover-go': { goes: Pick<TakeoverGo, 'id' | 'state' | 'titles'>[]; waiting: { id: number; titles: number }[] }
  'import-sources': { sources: { id: number }[] }
}

/** How each of them stands, without how far it is: as long as something goes on, it stands the same. */
const STANDS: { [Key in keyof Shown]: (data: Shown[Key]) => unknown } = {
  takeover: ({ run }) => [run?.id, run?.state],
  'takeover-list': ({ list, newest }) => [list?.id, newest?.id, newest?.state],
  'takeover-go': ({ goes, waiting }) =>
    goes.some((go) => isAtWork(go))
      ? ['at work', goes.map((go) => go.id)]
      : [goes.map((go) => [go.id, go.state, go.titles]), waiting.map((one) => [one.id, one.titles])],
  'import-sources': ({ sources }) => sources.map((source) => source.id),
}

/** What others show that is not right any more when one stands another way. */
const THEN: Record<keyof Shown, string[]> = {
  takeover: ['takeover-list', 'takeover-go', 'takeover-go-check', 'takeover-players', 'takeover-done', 'takeover-list-titles'],
  'takeover-list': ['takeover-go', 'takeover-go-check', 'takeover-done'],
  'takeover-go': ['takeover-list', 'takeover-go-check', 'takeover-done', 'takeover-list-titles'],
  'import-sources': ['takeover', 'takeover-go-check', 'takeover-done'],
}

/**
 * Each card of the page asks for its own part, and some are hidden while there is nothing. So when one part ends or
 * changes, by whoever it was, the others are asked again. Returns how to stop that.
 */
export function followTakeover(client: QueryClient): () => void {
  const stood = new Map<string, string>()
  const look = (queryKey: readonly unknown[], data: unknown) => {
    const key = queryKey[0] as keyof Shown
    if (queryKey.length !== 1 || data === undefined || !(key in STANDS)) return
    const before = stood.get(key)
    const now = JSON.stringify(STANDS[key](data as never))
    stood.set(key, now)
    if (before === undefined || before === now) return
    for (const other of THEN[key]) void client.invalidateQueries({ queryKey: [other] })
  }
  const cache = client.getQueryCache()
  for (const query of cache.getAll()) look(query.queryKey, query.state.data)
  return cache.subscribe((event) => {
    if (event.type === 'updated' && event.action.type === 'success') look(event.query.queryKey, event.query.state.data)
  })
}
