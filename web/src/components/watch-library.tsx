import { type InfiniteData, keepPreviousData, useInfiniteQuery, useQuery, useQueryClient } from '@tanstack/react-query'
import { ArrowDownIcon, ArrowUpIcon, CaseSensitiveIcon, ChevronUpIcon, CompassIcon, LibraryIcon, SearchIcon, XIcon } from 'lucide-react'
import { useDeferredValue, useEffect, useRef, useState } from 'react'
import { Link, useSearchParams } from 'react-router-dom'

import { HomeTileCard } from '@/components/home-tile'
import { LibrarySelector } from '@/components/library-selector'
import { EmptyState } from '@/components/page'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Skeleton } from '@/components/ui/skeleton'
import { YearRange } from '@/components/year-range'
import { useSavePreferences } from '@/hooks/use-preferences'
import { useStreaming } from '@/hooks/use-streaming'
import { api, type Library } from '@/lib/api'
import { chipsOf, goesDown, listQuery, readWatchView, SORTS, tidyView, turned, WATCHED, withWatchView, type WatchView } from '@/lib/library-view'
import { discoverParams } from '@/lib/discover-view'
import { selectClass } from '@/lib/styles'
import { cn } from '@/lib/utils'

const PAGE = 60

const KIND = { movie: 'Movies', series: 'Series', anime: 'Anime', music: 'Music' }

/**
 * What is here to watch, sorted and filtered by the server and read in pages as one scrolls. The choice is in the address
 * and is remembered for each library and person. For everybody who watches, a child's profile too.
 *
 * `searching`: the Search page. It also asks for the kind and for what is not downloaded, and remembers nothing.
 * `discover`: when nothing is found, it leads to Discover with the same words.
 */
export function WatchLibrary({
  libraries,
  chosen,
  choose,
  searching = false,
  discover = false,
}: {
  libraries: Library[]
  chosen: Library | null
  choose: (id: number | null) => void
  searching?: boolean
  discover?: boolean
}) {
  const streaming = useStreaming()
  const [params, setParams] = useSearchParams()
  const queryClient = useQueryClient()
  const preferences = useQuery({ queryKey: ['preferences'], queryFn: api.preferences, staleTime: Infinity })
  const save = useSavePreferences()
  const key = chosen ? String(chosen.id) : 'all'
  const library = chosen?.id ?? null
  const view = readWatchView(params) ?? tidyView(searching ? {} : { ...preferences.data?.preferences.libraryViews?.[key] })
  const words = params.get('q') ?? ''
  // Only the Search page has these two.
  const only = new URLSearchParams()
  const kind = (['movie', 'series', 'anime'] as const).find((k) => searching && k === params.get('kind'))
  const show = (['all', 'missing'] as const).find((s) => searching && s === params.get('show'))
  if (kind) only.set('kind', kind)
  if (show) only.set('show', show)
  const query = [listQuery(library, view, useDeferredValue(words)), only.toString()].filter(Boolean).join('&')
  const setOnly = (name: 'kind' | 'show' | 'q', value: string) =>
    setParams(
      (before) => {
        const next = new URLSearchParams(before)
        if (value === '') next.delete(name)
        else next.set(name, value)
        return next
      },
      { replace: true },
    )
  // Where the list begins: at a letter that was chosen, else at its start. It belongs to one list.
  const [jump, setJump] = useState<{ query: string; from: number; seq: number } | null>(null)
  const from = jump?.query === query ? jump.from : 0
  const jumpSeq = jump?.query === query ? jump.seq : 0

  const change = (next: WatchView) => {
    const tidy = tidyView({ ...next })
    setParams((before) => withWatchView(before, tidy), { replace: true })
    if (!searching) save.mutate({ libraryViews: { [key]: Object.keys(tidy).length > 0 ? tidy : null } })
  }

  const inIt = [listQuery(library, {}, ''), only.toString()].filter(Boolean).join('&')
  const filters = useQuery({ queryKey: ['watch-home', 'library-filters', inIt], queryFn: () => api.playLibraryFilters(inIt), placeholderData: keepPreviousData })
  const byName = (view.sort ?? 'name') === 'name' && !goesDown(view)
  const letters = useQuery({
    queryKey: ['watch-home', 'library-letters', query],
    queryFn: () => api.playLibraryLetters(query),
    enabled: byName && !preferences.isPending,
    placeholderData: keepPreviousData,
  })
  const list = useInfiniteQuery({
    queryKey: ['watch-home', 'library', query, from],
    queryFn: ({ pageParam }) => api.playLibrary(query, pageParam.from, pageParam.limit),
    initialPageParam: { from, limit: PAGE },
    getNextPageParam: (last, _all, at) => (at.from + last.tiles.length < last.total && last.tiles.length > 0 ? { from: at.from + at.limit, limit: PAGE } : undefined),
    getPreviousPageParam: (_first, _all, at) => (at.from > 0 ? { from: Math.max(0, at.from - PAGE), limit: Math.min(PAGE, at.from) } : undefined),
    // Wait for what is remembered, so that the list is not read twice.
    enabled: !preferences.isPending,
    placeholderData: keepPreviousData,
  })
  // Without watching switched on, a tile opens its title.
  const tiles = (list.data?.pages.flatMap((page) => page.tiles) ?? []).map((tile) => (streaming ? tile : { ...tile, playable: false, itemId: null }))
  const total = list.data?.pages.at(-1)?.total ?? 0

  // The next page loads by itself when the end comes near. The button stays for the keyboard.
  const more = useRef<HTMLDivElement>(null)
  const { hasNextPage, isFetchingNextPage, fetchNextPage } = list
  useEffect(() => {
    const end = more.current
    if (!end || !hasNextPage || isFetchingNextPage || typeof IntersectionObserver === 'undefined') return
    const watcher = new IntersectionObserver((entries) => entries.some((entry) => entry.isIntersecting) && void fetchNextPage(), { rootMargin: '900px' })
    watcher.observe(end)
    return () => watcher.disconnect()
  }, [hasNextPage, isFetchingNextPage, fetchNextPage, tiles.length])

  const top = useRef<HTMLDivElement>(null)
  const [lettersOpen, setLettersOpen] = useState(false)
  const goTo = (at: number) => {
    setLettersOpen(false)
    // Trim any earlier pages prepended by `fetchPreviousPage` so re-jumping to the same letter lands at its start.
    const existingKey = ['watch-home', 'library', query, at] as const
    queryClient.setQueryData<InfiniteData<Awaited<ReturnType<typeof api.playLibrary>>, { from: number; limit: number }>>(existingKey, (data) => {
      if (!data) return data
      const idx = data.pageParams.findIndex((p) => p.from === at)
      if (idx <= 0) return data
      return {
        pages: data.pages.slice(idx),
        pageParams: data.pageParams.slice(idx),
      }
    })
    setJump((before) => ({ query, from: at, seq: (before?.seq ?? 0) + 1 }))
  }
  useEffect(() => {
    // Scroll after commit so mobile `lettersOpen` unmounts before measuring `top`.
    if (jumpSeq > 0) top.current?.scrollIntoView({ block: 'start' })
  }, [jumpSeq])
  const alphabet = byName && total > 0 && (letters.data?.letters.length ?? 0) > 1 ? (letters.data?.letters ?? []) : []
  const firstPageFrom = list.isPlaceholderData ? from : ((list.data?.pageParams[0] as { from: number } | undefined)?.from ?? from)
  const current = alphabet.findLast((l) => Number(l.at) <= firstPageFrom)?.letter

  const chips = chipsOf(view)
  const genres = view.genre?.split('|') ?? []
  const down = goesDown(view)
  const Direction = down ? ArrowDownIcon : ArrowUpIcon
  const nothing = !list.isPending && !list.isError && tiles.length === 0

  const letterButton = (l: { letter: string; at: string; count: number }, small: boolean) => (
    <button
      key={l.letter}
      type="button"
      aria-label={`${l.letter === '#' ? 'Digits and signs' : l.letter === '…' ? 'Other scripts' : l.letter}, ${l.count} ${l.count === 1 ? 'title' : 'titles'}`}
      aria-current={l.letter === current && firstPageFrom > 0 ? 'true' : undefined}
      onClick={() => goTo(Number(l.at))}
      className={cn(
        'rounded-md font-medium outline-none ring-ring transition hover:bg-muted hover:text-foreground focus-visible:ring-2',
        small ? 'w-6 py-px text-xs' : 'size-10 bg-muted/60 text-sm',
        l.letter === current && firstPageFrom > 0 ? 'text-primary' : 'text-muted-foreground',
      )}
    >
      {l.letter}
    </button>
  )

  return (
    <>
      <div className="mb-3 flex flex-wrap items-center gap-3">
        <div className="relative min-w-56 flex-1 sm:max-w-sm">
          <SearchIcon className="pointer-events-none absolute left-3 top-1/2 size-4 -translate-y-1/2 text-muted-foreground" />
          <Input
            type="search"
            aria-label="Search your library"
            placeholder={chosen && !searching ? `Search ${chosen.name}` : 'Search your library'}
            autoFocus={searching}
            className="pl-9"
            value={words}
            onChange={(e) => setOnly('q', e.target.value)}
          />
        </div>
        <LibrarySelector libraries={libraries} chosen={chosen} choose={choose} />
      </div>
      <div role="group" aria-label="Sort and filter" className="mb-3 flex flex-wrap items-center gap-2">
        {searching && ((filters.data?.kinds.length ?? 0) > 1 || kind) && (
          <select aria-label="Kind" className={selectClass} value={kind ?? ''} onChange={(e) => setOnly('kind', e.target.value)}>
            <option value="">Every kind</option>
            {(['movie', 'series', 'anime'] as const).map((k) => (
              <option key={k} value={k}>
                {KIND[k]} ({filters.data?.kinds.find((f) => f.kind === k)?.count ?? 0})
              </option>
            ))}
          </select>
        )}
        <select aria-label="Sort by" className={selectClass} value={view.sort ?? 'name'} onChange={(e) => change({ ...view, sort: e.target.value as WatchView['sort'], order: undefined })}>
          {SORTS.map((sort) => (
            <option key={sort.value} value={sort.value}>
              By {sort.name.toLowerCase()}
            </option>
          ))}
        </select>
        <Button size="icon-sm" variant="outline" aria-label={down ? 'Highest or newest first; turn round' : 'Lowest or oldest first; turn round'} onClick={() => change(turned(view))}>
          <Direction />
        </Button>
        <select
          aria-label="Genre"
          className={cn(selectClass, 'max-w-40')}
          value=""
          onChange={(e) => change({ ...view, genre: [...genres, e.target.value].join('|') })}
        >
          <option value="">{genres.length > 0 ? 'And genre' : 'Genre'}</option>
          {filters.data?.genres
            .filter((genre) => !genres.includes(genre.name))
            .map((genre) => (
              <option key={genre.name} value={genre.name}>
                {genre.name} ({genre.count})
              </option>
            ))}
        </select>
        {searching ? (
          <YearRange value={view.year} onChange={(year) => change({ ...view, year })} />
        ) : (
          <select aria-label="Year" className={selectClass} value="" onChange={(e) => change({ ...view, year: e.target.value })}>
            <option value="">Year</option>
            {filters.data?.decades.map((decade) => (
              <option key={decade.from} value={`${decade.from}-${decade.from + 9}`}>
                {decade.from}s ({decade.count})
              </option>
            ))}
          </select>
        )}
        <select aria-label="Rating" className={selectClass} value="" onChange={(e) => change({ ...view, rating: e.target.value })}>
          <option value="">Rating</option>
          {[9, 8, 7, 6, 5].map((rating) => (
            <option key={rating} value={rating}>
              {rating} or more
            </option>
          ))}
        </select>
        <select aria-label="Watched" className={selectClass} value="" onChange={(e) => change({ ...view, watched: e.target.value as WatchView['watched'] })}>
          <option value="">Watched</option>
          {WATCHED.map((watched) => (
            <option key={watched.value} value={watched.value}>
              {watched.name}
            </option>
          ))}
        </select>
        {searching && (
          <select aria-label="Downloaded" className={selectClass} value={show ?? ''} onChange={(e) => setOnly('show', e.target.value)}>
            <option value="">Downloaded</option>
            <option value="missing">Not downloaded</option>
            <option value="all">Downloaded or not</option>
          </select>
        )}
        {alphabet.length > 0 && (
          <Button size="sm" variant="outline" className="md:hidden" aria-expanded={lettersOpen} onClick={() => setLettersOpen(!lettersOpen)}>
            <CaseSensitiveIcon /> Letters
          </Button>
        )}
      </div>
      {lettersOpen && alphabet.length > 0 && (
        <div role="group" aria-label="Go to a letter" className="mb-3 flex flex-wrap gap-1 md:hidden">
          {alphabet.map((l) => letterButton(l, false))}
        </div>
      )}
      <div ref={top} className="mb-5 flex scroll-mt-15 flex-wrap items-center gap-2 text-sm text-muted-foreground">
        {chips.map((chip) => (
          <Button key={chip.words} size="sm" variant="secondary" aria-label={`Without ${chip.words}`} onClick={() => change(chip.without)}>
            {chip.words} <XIcon />
          </Button>
        ))}
        {chips.length > 1 && (
          <Button size="sm" variant="ghost" onClick={() => change({ sort: view.sort, order: view.order })}>
            Without all
          </Button>
        )}
        {!list.isPending && !nothing && (
          <span aria-live="polite">
            {total} {total === 1 ? 'title' : 'titles'}
          </span>
        )}
      </div>
      {list.isPending && <Skeleton className="h-64 w-full" />}
      {list.isError && <p className="text-sm text-destructive">Could not load the library: {list.error.message}</p>}
      {nothing && (
        <EmptyState icon={LibraryIcon} title={words.trim() !== '' ? (chips.length > 0 ? 'Nothing with that name fits these filters' : 'Nothing with that name') : chips.length > 0 ? 'Nothing matches this filter' : 'Nothing here yet'}>
          {words.trim() === '' && (chips.length > 0 ? 'Take a filter away to see more.' : 'What can be watched appears here.')}
          {words.trim() !== '' && (discover ? 'It is not in your library.' : 'Try another word.')}
          {words.trim() !== '' && discover && (
            <div className="mt-4">
              <Button render={<Link to={`/discover?${discoverParams({ kind: kind ?? chosen?.kind ?? 'movie', words, list: 'trending' })}`} />}>
                <CompassIcon /> Look in Discover
              </Button>
            </div>
          )}
        </EmptyState>
      )}
      {tiles.length > 0 && (
        <div className="flex gap-4">
          <div className={cn('min-w-0 flex-1 transition-opacity', list.isPlaceholderData && 'opacity-60')}>
            {list.hasPreviousPage && (
              <Button size="sm" variant="ghost" className="mb-4" disabled={list.isFetchingPreviousPage} onClick={() => void list.fetchPreviousPage()}>
                <ChevronUpIcon /> What comes before
              </Button>
            )}
            <ul className="grid grid-cols-[repeat(auto-fill,minmax(9rem,1fr))] gap-x-4 gap-y-6">
              {tiles.map((tile) => (
                <HomeTileCard key={tile.titleId} tile={tile} wide />
              ))}
            </ul>
            <div ref={more} className="mt-6 flex justify-center">
              {hasNextPage && (
                <Button variant="outline" disabled={isFetchingNextPage} onClick={() => void fetchNextPage()}>
                  Show more
                </Button>
              )}
            </div>
          </div>
          {alphabet.length > 0 && (
            <nav aria-label="Go to a letter" className="sticky top-20 hidden max-h-[calc(100vh-6rem)] shrink-0 flex-col self-start overflow-y-auto md:flex">
              {alphabet.map((l) => letterButton(l, true))}
            </nav>
          )}
        </div>
      )}
    </>
  )
}
