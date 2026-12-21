import { keepPreviousData, useInfiniteQuery, useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { CheckIcon, KeyRoundIcon, Loader2Icon, PlusIcon, SearchIcon, SearchXIcon, SparklesIcon } from 'lucide-react'
import { useEffect, useRef, useState } from 'react'
import { Link, useNavigate, useSearchParams } from 'react-router-dom'
import { toast } from 'sonner'
import { AnidbResults } from '@/components/anidb-results'
import { Credits } from '@/components/credits'
import { MediaCard, MediaGrid } from '@/components/media'
import { EmptyState, PageHeader } from '@/components/page'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Switch } from '@/components/ui/switch'
import { LibrarySelect } from '@/components/library-select'
import { RequestButton } from '@/components/request-button'
import { useLibraryChoice } from '@/hooks/use-library-choice'
import { useSavePreferences } from '@/hooks/use-preferences'
import { ApiError, api, type BrowseList, type BrowseSort, type MediaKind, type SearchPage, type SearchResult } from '@/lib/api'
import { keepParam } from '@/lib/discover-card'
import { selectClass } from '@/lib/styles'

/** An artist is opened, not requested: the albums are asked for one by one on the artist's page. */
function ArtistButton({ result }: { result: SearchResult }) {
  const navigate = useNavigate()
  const queryClient = useQueryClient()
  const library = useLibraryChoice('music')
  const open = useMutation({
    mutationFn: () => api.addArtist(result.mbid ?? '', library.libraryId),
    onSuccess: ({ title }) => {
      void queryClient.invalidateQueries({ queryKey: ['titles'] })
      navigate(`/titles/${title.id}`)
    },
    onError: (error) => toast.error(error.message),
  })
  if (result.titleId) {
    return (
      <Button variant="secondary" size="sm" className="w-full" render={<Link to={`/titles/${result.titleId}`} />}>
        <CheckIcon /> View
      </Button>
    )
  }
  return (
    <div className="grid gap-1.5">
      {library.hasChoice && (
        <LibrarySelect
          label={`Library for ${result.name}`}
          options={library.options}
          value={library.libraryId}
          onChange={library.setLibraryId}
          disabled={open.isPending}
        />
      )}
      <Button size="sm" className="w-full" disabled={open.isPending} onClick={() => open.mutate()}>
        {open.isPending ? <Loader2Icon className="animate-spin" /> : <PlusIcon />} Show albums
      </Button>
    </div>
  )
}

const KINDS = ['movie', 'series', 'anime', 'music'] as const

function address(kind: MediaKind, query: string): Record<string, string> {
  return { ...(kind === 'movie' ? {} : { kind }), ...(query === '' ? {} : { q: query }) }
}

/** The lists to browse, with the name each has for movies and for series. */
const LISTS = [
  { value: 'trending', movie: 'Trending this week', series: 'Trending this week' },
  { value: 'popular', movie: 'Popular', series: 'Popular' },
  { value: 'upcoming', movie: 'Coming soon', series: 'On the air now' },
  { value: 'recommended', movie: 'Recommended for you', series: 'Recommended for you' },
] as const

const LABEL: Record<MediaKind, string> = { movie: 'Movies', series: 'Series', anime: 'Anime', music: 'Music' }

export function DiscoverPage({ isAdmin }: { isAdmin: boolean }) {
  // The kind and the words are kept in the address, so a refresh or the back button shows the same search.
  const [params, setParams] = useSearchParams()
  const kind = KINDS.find((option) => option === params.get('kind')) ?? 'movie'
  const urlRawQuery = params.get('q') ?? ''
  const query = urlRawQuery.trim()
  const [draft, setDraft] = useState<{ base: string; text: string } | null>(null)
  const text = draft && draft.base === urlRawQuery ? draft.text : urlRawQuery
  const setText = (next: string) => setDraft({ base: urlRawQuery, text: next })
  const setKind = (next: MediaKind) => {
    setDraft(null)
    setParams(address(next, text.trim()), { replace: true })
  }
  // Search a moment after typing stops, not on every key.
  useEffect(() => {
    const trimmed = text.trim()
    if (trimmed === query) return
    const timer = setTimeout(() => setParams(address(kind, trimmed), { replace: true }), 350)
    return () => clearTimeout(timer)
  }, [kind, text, query, setParams])

  const nextPage = (last: SearchPage) => ((last.page ?? 1) < (last.pages ?? 1) ? (last.page ?? 1) + 1 : undefined)
  const search = useInfiniteQuery({
    queryKey: ['search', kind, query],
    queryFn: ({ pageParam }) => api.search(kind, query, pageParam),
    initialPageParam: 1,
    getNextPageParam: nextPage,
    enabled: query.length > 1,
    placeholderData: keepPreviousData,
    retry: false,
  })
  // With nothing typed, a list to browse is shown. Music has none.
  const [list, setList] = useState<BrowseList>('trending')
  // The genres differ between movies and series, so a choice is tied to the kind it was chosen for.
  const [genreChoice, setGenreChoice] = useState<{ kind: MediaKind; id: number } | null>(null)
  const genre = genreChoice?.kind === kind ? genreChoice.id : null
  const setGenre = (id: number | null) => setGenreChoice(id === null ? null : { kind, id })
  const [sort, setSort] = useState<BrowseSort>('popular')
  const browsing = query.length <= 1 && kind !== 'music'
  const genres = useQuery({ queryKey: ['genres', kind], queryFn: () => api.genres(kind), enabled: browsing, staleTime: Infinity, retry: false })
  // Titles already in a library are left out of the lists unless the person asked to see them.
  // The choice is kept with the account, so it follows them to another browser.
  const preferences = useQuery({ queryKey: ['preferences'], queryFn: api.preferences, staleTime: Infinity })
  const savePreferences = useSavePreferences()
  const [showOwnedNow, setShowOwnedNow] = useState<boolean | null>(null)
  const showOwned = showOwnedNow ?? preferences.data?.preferences.discoverShowOwned ?? false
  const setShowOwned = (show: boolean) => {
    setShowOwnedNow(show)
    savePreferences.mutate({ discoverShowOwned: show })
  }
  // Titles added during this visit stay in the list when it loads again, so a card does not
  // vanish under the hand. A new list starts afresh.
  const kept = useRef(new Set<number>())
  useEffect(() => kept.current.clear(), [kind, list, genre, sort, showOwned])
  const browse = useInfiniteQuery({
    queryKey: ['search', 'browse', kind, list, genre, sort, showOwned],
    queryFn: ({ pageParam }) => api.browse(kind, list, pageParam, genre, sort, showOwned, keepParam(kept.current)),
    initialPageParam: 1,
    getNextPageParam: nextPage,
    // Wait for the saved choice, so the list is not read twice.
    enabled: browsing && !preferences.isPending,
    placeholderData: keepPreviousData,
    retry: false,
    staleTime: 10 * 60 * 1000,
  })
  const active = browsing ? browse : search
  const failure = active.error
  const notConfigured = failure instanceof ApiError && failure.code === 'not_configured'
  // A title can be on two pages of a list that moved in between: it is shown once.
  const seen = new Set<string>()
  const shown = (browsing || query.length > 1 ? active.data?.pages.flatMap((page) => page.results) : undefined)?.filter((result) => {
    const key = `${result.kind}-${result.tmdbId ?? result.mbid}`
    return seen.has(key) ? false : (seen.add(key), true)
  })

  const hidden = browsing ? (browse.data?.pages.reduce((sum, page) => sum + (page.hidden ?? 0), 0) ?? 0) : 0

  // The next page loads by itself when the end of the list comes near. The button stays for
  // a browser that does not tell when that is, and for the keyboard.
  const more = useRef<HTMLDivElement>(null)
  const { hasNextPage, isFetchingNextPage, fetchNextPage } = active
  const count = shown?.length ?? 0
  useEffect(() => {
    const end = more.current
    if (!end || !hasNextPage || isFetchingNextPage || typeof IntersectionObserver === 'undefined') return
    const watcher = new IntersectionObserver((entries) => entries.some((entry) => entry.isIntersecting) && void fetchNextPage(), {
      rootMargin: '600px',
    })
    watcher.observe(end)
    return () => watcher.disconnect()
  }, [hasNextPage, isFetchingNextPage, fetchNextPage, count])

  return (
    <>
      <PageHeader
        title="Discover"
        description={
          isAdmin
            ? 'Find a movie, a series or an artist. Request it, or add it first to change its settings.'
            : 'Find a movie, a series or an artist and request it.'
        }
      />
      <div role="group" aria-label="What to search" className="mb-4 inline-flex gap-1 rounded-xl bg-muted/60 p-1">
        {KINDS.map((option) => (
          <Button key={option} size="sm" variant={kind === option ? 'default' : 'ghost'} aria-pressed={kind === option} onClick={() => setKind(option)}>
            {LABEL[option]}
          </Button>
        ))}
      </div>
      <div className="relative mb-8 max-w-xl">
        <SearchIcon className="pointer-events-none absolute left-3 top-1/2 size-4 -translate-y-1/2 text-muted-foreground" />
        <Input
          type="search"
          aria-label={`Search ${LABEL[kind].toLowerCase()}`}
          placeholder={kind === 'music' ? 'Search artists…' : `Search ${LABEL[kind].toLowerCase()}…`}
          autoFocus
          value={text}
          onChange={(e) => setText(e.target.value)}
          className="h-11 rounded-xl pl-9 text-base"
        />
        {search.isFetching && <Loader2Icon className="absolute right-3 top-1/2 size-4 -translate-y-1/2 animate-spin text-muted-foreground" />}
      </div>

      {notConfigured && (
        <EmptyState icon={KeyRoundIcon} title={failure.message.includes('refused') ? 'TMDB refused the API key' : 'Search needs a TMDB API key'}>
          {isAdmin ? (
            <>
              {failure.message.includes('refused') ? 'Replace your key' : 'Add your key'} under Metadata in{' '}
              <Link to="/settings" className="text-primary underline-offset-4 hover:underline">
                Settings
              </Link>
              . A key is free from themoviedb.org.
            </>
          ) : (
            'Ask the admin to add a TMDB API key in Settings.'
          )}
        </EmptyState>
      )}
      {failure && !notConfigured && (
        <EmptyState icon={SearchXIcon} title={browsing ? 'The list could not be loaded' : 'The search did not work'}>
          {failure.message}
        </EmptyState>
      )}
      {browsing && !notConfigured && (
        <div role="group" aria-label="What to show" className="mb-6 flex flex-wrap items-center gap-1">
          {genre === null &&
            LISTS.map((option) => (
              <Button
                key={option.value}
                size="sm"
                variant={list === option.value ? 'secondary' : 'ghost'}
                aria-pressed={list === option.value}
                onClick={() => setList(option.value)}
              >
                {kind === 'movie' ? option.movie : option.series}
              </Button>
            ))}
          {(genres.data?.genres.length ?? 0) > 0 && (
            <select
              aria-label="Genre"
              className={`${selectClass} h-8 w-auto ${genre === null ? 'ml-2' : ''}`}
              value={genre ?? ''}
              onChange={(e) => setGenre(e.target.value === '' ? null : Number(e.target.value))}
            >
              <option value="">All genres</option>
              {genres.data?.genres.map((option) => (
                <option key={option.id} value={option.id}>
                  {option.name}
                </option>
              ))}
            </select>
          )}
          {genre !== null && (
            <select aria-label="Order" className={`${selectClass} h-8 w-auto`} value={sort} onChange={(e) => setSort(e.target.value as BrowseSort)}>
              <option value="popular">Most popular first</option>
              <option value="rated">Best rated first</option>
              <option value="newest">Newest first</option>
            </select>
          )}
          {browse.isFetching && !browse.isFetchingNextPage && <Loader2Icon className="ml-2 size-4 animate-spin text-muted-foreground" />}
          <label className="ml-auto flex items-center gap-2 text-sm text-muted-foreground">
            <Switch checked={showOwned} onCheckedChange={setShowOwned} />
            Show titles already in the library
          </label>
        </div>
      )}
      {browsing && !showOwned && hidden > 0 && (
        <p className="-mt-4 mb-6 text-xs text-muted-foreground">
          {hidden === 1 ? '1 title already in your library is hidden.' : `${hidden} titles already in your library are hidden.`}
        </p>
      )}
      {!failure && query.length <= 1 && kind === 'music' && (
        <EmptyState icon={SparklesIcon} title="Start typing to search">
          Artists and their albums come from MusicBrainz. An album you request joins the catalogue and stays there.
        </EmptyState>
      )}
      {browsing && list === 'recommended' && genre === null && browse.data && shown?.length === 0 && (
        <EmptyState icon={SparklesIcon} title="Nothing to recommend yet">
          {(browse.data.pages[0]?.basedOn ?? 0) === 0
            ? `This list is made from the ${LABEL[kind].toLowerCase()} you watched or requested. Watch or request a few and come back.`
            : showOwned
              ? 'TMDB recommends nothing new for what you watched.'
              : 'Everything TMDB recommends for what you watched is in the library already.'}
        </EmptyState>
      )}
      {search.data && query.length > 1 && shown?.length === 0 && (
        <EmptyState icon={SearchXIcon} title={`Nothing found for “${query}”`}>
          Check the spelling or try the original title.
        </EmptyState>
      )}
      {shown && shown.length > 0 && (
        <MediaGrid>
          {shown.map((result) => (
            <MediaCard
              key={`${result.kind}-${result.tmdbId ?? result.mbid}`}
              name={result.name}
              year={result.year}
              posterPath={result.posterPath}
              state={result.state}
              to={result.titleId ? `/titles/${result.titleId}` : result.tmdbId ? `/discover/${result.kind}/${result.tmdbId}` : undefined}
              detail={result.kind === 'music' ? (result.overview ?? undefined) : undefined}
              action={
                result.kind === 'music' ? (
                  <ArtistButton result={result} />
                ) : (
                  <RequestButton result={result} isAdmin={isAdmin} onAdded={(tmdbId) => kept.current.add(tmdbId)} />
                )
              }
            />
          ))}
        </MediaGrid>
      )}
      {kind === 'anime' && !browsing && <AnidbResults query={query} isAdmin={isAdmin} />}
      {shown && shown.length > 0 && active.hasNextPage && (
        <div ref={more} className="mt-8 flex justify-center">
          <Button variant="outline" disabled={active.isFetchingNextPage} onClick={() => void active.fetchNextPage()}>
            {active.isFetchingNextPage && <Loader2Icon className="animate-spin" />} Show more
          </Button>
        </div>
      )}
      <Credits className="mt-12" />
    </>
  )
}
