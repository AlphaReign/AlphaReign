/**
 * What the Discover page shows, kept in the address so that Back, a reload and a link show the same:
 * `/discover?kind=series&list=popular&genre=35&year=1990-1999&rating=7&sort=rated&q=words`. What is as usual is left out.
 */

import type { MediaKind } from './api.ts'

export const KINDS = ['movie', 'series', 'anime', 'music'] as const

/** The lists of `GET /discover`, with the name each has here. */
export const LISTS = [
  { value: 'trending', name: 'Trending this week' },
  { value: 'popular', name: 'Popular' },
  { value: 'upcoming', name: 'Coming soon' },
  { value: 'on_the_air', name: 'On the air now' },
  { value: 'recommended', name: 'Recommended for you' },
] as const

export type DiscoverList = (typeof LISTS)[number]['value']

export const ORDERS = [
  { value: 'popular', name: 'Most popular first' },
  { value: 'rated', name: 'Best rated first' },
  { value: 'newest', name: 'Newest first' },
] as const

export type DiscoverSort = (typeof ORDERS)[number]['value']

export interface DiscoverView {
  kind: MediaKind
  words: string
  list: DiscoverList
  /** The number of a genre at TMDB; films and series have other numbers. */
  genre?: number
  /** 1999, 1990-1999, 2020- or -1950. */
  year?: string
  /** At least so much. */
  rating?: number
  /** Left out: the list's own order, or the best match for words. */
  sort?: DiscoverSort
}

/** The lists there are for a kind. A film is not on the air. */
export function listsOf(kind: MediaKind) {
  return LISTS.filter((list) => kind !== 'music' && (kind !== 'movie' || list.value !== 'on_the_air'))
}

export const YEARS = /^(\d{4}|\d{4}-(\d{4})?|-\d{4})$/

export function readDiscoverView(params: URLSearchParams): DiscoverView {
  const kind = KINDS.find((k) => k === params.get('kind')) ?? 'movie'
  const genre = Number(params.get('genre'))
  const rating = Number(params.get('rating'))
  const year = params.get('year') ?? ''
  return {
    kind,
    words: params.get('q') ?? '',
    list: listsOf(kind).find((list) => list.value === params.get('list'))?.value ?? 'trending',
    genre: Number.isInteger(genre) && genre > 0 ? genre : undefined,
    year: YEARS.test(year) ? year : undefined,
    rating: rating > 0 && rating <= 10 ? rating : undefined,
    sort: ORDERS.find((order) => order.value === params.get('sort'))?.value,
  }
}

/** Another kind keeps the words and every filter but the genre, whose numbers are others. */
export function withKind(view: DiscoverView, kind: MediaKind): DiscoverView {
  const list = listsOf(kind).some((l) => l.value === view.list) ? view.list : 'trending'
  return { ...view, kind, list, genre: view.kind === kind ? view.genre : undefined }
}

export function discoverParams(view: DiscoverView): URLSearchParams {
  const params = new URLSearchParams()
  if (view.kind !== 'movie') params.set('kind', view.kind)
  if (view.words.trim() !== '') params.set('q', view.words.trim())
  if (view.list !== 'trending') params.set('list', view.list)
  if (view.genre) params.set('genre', String(view.genre))
  if (view.year) params.set('year', view.year)
  if (view.rating) params.set('rating', String(view.rating))
  if (view.sort) params.set('sort', view.sort)
  return params
}

/** What the server is asked. */
export function discoverQuery(view: DiscoverView, showOwned: boolean): string {
  const params = discoverParams(view)
  params.set('kind', view.kind)
  if (view.words.trim() !== '') params.delete('list')
  params.set('owned', showOwned ? 'show' : 'hide')
  return params.toString()
}

export function hasFilters(view: DiscoverView): boolean {
  return view.genre !== undefined || view.year !== undefined || view.rating !== undefined
}

/** Two fields for years as one value; undefined when both are empty. */
export function yearsOf(from: string, to: string): string | undefined {
  if (from === '' && to === '') return undefined
  return from === to ? from : `${from}-${to}`
}

export function yearFields(year: string | undefined): [string, string] {
  if (!year) return ['', '']
  if (!year.includes('-')) return [year, year]
  const [from, to] = year.split('-')
  return [from, to]
}
