/**
 * What the Library page shows, kept in the address so that a view can be bookmarked, shared,
 * opened in a new tab and reloaded: `/library?library=series&show=on-disk&q=dark`.
 *
 * A library is named by its folder, which is unique and readable. What is left at its default is
 * left out of the address.
 */

export type LibraryFilter = 'all' | 'on_disk' | 'not_on_disk'

export interface LibraryView {
  /** The folder of the library shown, or null for every library. */
  library: string | null
  filter: LibraryFilter
  /** Words the names are searched for. */
  words: string
}

const SHOW: Record<string, LibraryFilter> = { 'on-disk': 'on_disk', 'not-on-disk': 'not_on_disk' }

export function readLibraryView(params: URLSearchParams): LibraryView {
  const library = params.get('library')?.trim() || null
  return { library, filter: SHOW[params.get('show') ?? ''] ?? 'all', words: params.get('q') ?? '' }
}

export function libraryViewParams(view: LibraryView): URLSearchParams {
  const params = new URLSearchParams()
  if (view.library) params.set('library', view.library)
  const show = Object.entries(SHOW).find(([, filter]) => filter === view.filter)?.[0]
  if (show) params.set('show', show)
  if (view.words !== '') params.set('q', view.words)
  return params
}
