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

// ----- The view for people who watch: sorted and filtered by the server, and remembered -----

export const SORTS = [
  { value: 'name', name: 'Name', down: false },
  { value: 'added', name: 'Date added', down: true },
  { value: 'year', name: 'Year', down: true },
  { value: 'rating', name: 'Rating', down: true },
  { value: 'played', name: 'Last watched', down: true },
] as const

export type LibrarySort = (typeof SORTS)[number]['value']

export const WATCHED = [
  { value: 'no', name: 'Not watched' },
  { value: 'started', name: 'Started' },
  { value: 'yes', name: 'Watched' },
] as const

/** What a person chose for a library, each as the server takes it; what is left out is as usual. */
export interface WatchView {
  sort?: LibrarySort
  order?: 'asc' | 'desc'
  /** Several with | between: all of them. */
  genre?: string
  /** 1999, 1990-1999, 2020- or -1950. */
  year?: string
  /** At least so much. */
  rating?: string
  watched?: 'yes' | 'no' | 'started'
}

const CHOICES = ['sort', 'order', 'genre', 'year', 'rating', 'watched'] as const

/** Without what is as usual anyway, and without what the server would refuse. */
export function tidyView(view: Record<string, string | null | undefined>): WatchView {
  const sort = SORTS.find((s) => s.value === view.sort) ?? SORTS[0]
  const usual = sort.down ? 'desc' : 'asc'
  const genre = (view.genre ?? '')
    .split('|')
    .map((g) => g.trim())
    .filter((g, n, all) => g !== '' && all.indexOf(g) === n)
    .slice(0, 10)
    .join('|')
  const rating = Number(view.rating)
  const out: WatchView = {}
  if (sort.value !== 'name') out.sort = sort.value
  if ((view.order === 'asc' || view.order === 'desc') && view.order !== usual) out.order = view.order
  if (genre) out.genre = genre
  if (/^(\d{1,4}|\d{1,4}-\d{0,4}|-\d{1,4})$/.test(view.year ?? '')) out.year = view.year as string
  if (rating > 0 && rating <= 10) out.rating = String(rating)
  const watched = WATCHED.find((w) => w.value === view.watched)
  if (watched) out.watched = watched.value
  return out
}

/** What the address says; null when it says nothing, so that what is remembered holds. */
export function readWatchView(params: URLSearchParams): WatchView | null {
  if (!CHOICES.some((name) => params.has(name))) return null
  return tidyView(Object.fromEntries(CHOICES.map((name) => [name, params.get(name)])))
}

/** The address with this view, and with everything else that was in it. A view as usual is said too, by its sort: else the remembered one would hold. */
export function withWatchView(params: URLSearchParams, view: WatchView): URLSearchParams {
  const next = new URLSearchParams(params)
  for (const name of CHOICES) next.delete(name)
  const tidy = tidyView({ ...view })
  for (const name of CHOICES) if (tidy[name]) next.set(name, tidy[name])
  if (Object.keys(tidy).length === 0) next.set('sort', 'name')
  return next
}

/** Whether the list goes from the highest to the lowest. */
export function goesDown(view: WatchView): boolean {
  return view.order ? view.order === 'desc' : (SORTS.find((s) => s.value === (view.sort ?? 'name'))?.down ?? false)
}

/** The other way round. */
export function turned(view: WatchView): WatchView {
  return tidyView({ ...view, order: goesDown(view) ? 'asc' : 'desc' })
}

export function yearWords(year: string): string {
  const [from, to] = year.includes('-') ? year.split('-') : [year, year]
  if (from === '') return `until ${to}`
  if (to === '') return `since ${from}`
  if (from !== to && Number(from) % 10 === 0 && Number(to) === Number(from) + 9) return `${from}s`
  return from === to ? from : `${from} to ${to}`
}

/** What is filtered by, one for each chip: its words, and the view without it. */
export function chipsOf(view: WatchView): { words: string; without: WatchView }[] {
  const genres = view.genre?.split('|') ?? []
  const chips: { words: string; without: WatchView }[] = genres.map((genre) => ({
    words: genre,
    without: { ...view, genre: genres.filter((g) => g !== genre).join('|') },
  }))
  if (view.year) chips.push({ words: yearWords(view.year), without: { ...view, year: undefined } })
  if (view.rating) chips.push({ words: `Rated ${view.rating} or more`, without: { ...view, rating: undefined } })
  const watched = WATCHED.find((w) => w.value === view.watched)
  if (watched) chips.push({ words: watched.name, without: { ...view, watched: undefined } })
  return chips.map((chip) => ({ words: chip.words, without: tidyView({ ...chip.without }) }))
}

/** The parameters of the server's list. */
export function listQuery(library: number | null, view: WatchView, words: string): string {
  const params = new URLSearchParams()
  if (library !== null) params.set('library', String(library))
  if (words.trim() !== '') params.set('q', words.trim())
  for (const [name, value] of Object.entries(tidyView({ ...view }))) params.set(name, value)
  return params.toString()
}
