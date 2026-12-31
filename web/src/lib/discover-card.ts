import type { ItemState, SearchResult } from './api.ts'

/** States in which a title in the library can still be requested. */
const REQUESTABLE: (ItemState | null)[] = [null, 'not_on_disk', 'deleted', 'unavailable']

/** What a Discover card offers: a link to the title once it is in the library, Request while
 *  a request is still possible, and Add (admins) while it is not in the library. */
export function cardActions(result: Pick<SearchResult, 'titleId' | 'state' | 'status'>, isAdmin: boolean) {
  // Asked for already, also while an admin has not allowed it yet.
  const asked = result.status === 'requested' || result.status === 'waiting'
  if (result.titleId) {
    return { view: `/titles/${result.titleId}`, request: !asked && REQUESTABLE.includes(result.state), add: false }
  }
  return { view: null, request: true, add: isAdmin }
}

/** The pages of a list with one card marked as added: in the library, not on disk. The pages
 *  are patched, not loaded again, so the card stays where it is. */
export function markAdded<T extends { pages: { results: SearchResult[] }[] }>(data: T | undefined, kind: string, tmdbId: number, titleId: number): T | undefined {
  if (!data) return data
  let changed = false
  const pages = data.pages.map((page) => ({
    ...page,
    results: page.results.map((result) => {
      if (result.kind !== kind || result.tmdbId !== tmdbId || result.titleId === titleId) return result
      changed = true
      return { ...result, titleId, state: result.state ?? ('not_on_disk' as const) }
    }),
  }))
  return changed ? { ...data, pages } : data
}
