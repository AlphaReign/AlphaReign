import { keepPreviousData, useInfiniteQuery, useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { CheckIcon, KeyRoundIcon, Loader2Icon, PlusIcon, SearchIcon, SearchXIcon, SparklesIcon, XIcon } from 'lucide-react'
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
import { YearRange } from '@/components/year-range'
import { useLibraryChoice } from '@/hooks/use-library-choice'
import { useSavePreferences } from '@/hooks/use-preferences'
import { ApiError, api, type MediaKind, type SearchResult } from '@/lib/api'
import { discoverParams, discoverQuery, hasFilters, KINDS, listsOf, ORDERS, readDiscoverView, withKind, type DiscoverSort, type DiscoverView } from '@/lib/discover-view'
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

const LABEL: Record<MediaKind, string> = { movie: 'Movies', series: 'Series', anime: 'Anime', music: 'Music' }

/** Everything beyond the library: lists to browse and search by words, both with the same filters. The server applies them. */
export function DiscoverPage({ isAdmin }: { isAdmin: boolean }) {
  // What is shown is kept in the address, so a refresh or the back button shows the same.
  const [params, setParams] = useSearchParams()
  const view = readDiscoverView(params)
  const { kind, list, genre, year, rating, sort } = view
  const query = view.words.trim()
  const [draft, setDraft] = useState<{ base: string; text: string } | null>(null)
  const text = draft && draft.base === view.words ? draft.text : view.words
  const address = (next: DiscoverView) => setParams(discoverParams(next), { replace: true })
  // The words that are being typed go along with every other choice.
  const change = (next: Partial<DiscoverView>) => address({ ...view, words: text, ...next })
  // Search a moment after typing stops, not on every key.
  useEffect(() => {
    const trimmed = text.trim()
    if (trimmed === query) return
    const timer = setTimeout(() => setParams((before) => discoverParams({ ...readDiscoverView(before), words: trimmed }), { replace: true }), 350)
    return () => clearTimeout(timer)
  }, [text, query, setParams])

  const music = kind === 'music'
  const typed = query !== ''
  const genres = useQuery({ queryKey: ['genres', kind], queryFn: () => api.discoverFilters(kind), enabled: !music, staleTime: Infinity, retry: false })
  // Titles that are here are left out of the lists unless the person asked to see them. The choice is kept with the
  // account, so it follows them to another browser. Who types a name often looks for their own copy: words show them.
  const preferences = useQuery({ queryKey: ['preferences'], queryFn: api.preferences, staleTime: Infinity })
  const savePreferences = useSavePreferences()
  const [listsShow, setListsShow] = useState<boolean | null>(null)
  const [wordsShow, setWordsShow] = useState(true)
  const showOwned = typed ? wordsShow : (listsShow ?? preferences.data?.preferences.discoverShowOwned ?? false)
  const setShowOwned = (show: boolean) => {
    if (typed) return setWordsShow(show)
    setListsShow(show)
    savePreferences.mutate({ discoverShowOwned: show })
  }
  const asked = discoverQuery(view, showOwned)
  const found = useInfiniteQuery({
    queryKey: ['search', 'discover', asked],
    queryFn: ({ pageParam }) => api.discover(asked, pageParam),
    initialPageParam: '',
    getNextPageParam: (last) => last.nextCursor,
    // Wait for the saved choice, so the list is not read twice.
    enabled: (typed || !music) && !preferences.isPending,
    placeholderData: keepPreviousData,
    retry: false,
    staleTime: 10 * 60 * 1000,
  })
  const failure = found.error
  const notConfigured = failure instanceof ApiError && failure.code === 'not_configured'
  const pages = music && !typed ? undefined : found.data?.pages
  const first = pages?.[0]
  // A title can be on two pages of a list that moved in between: it is shown once.
  const seen = new Set<string>()
  const shown = pages
    ?.flatMap((page) => page.results)
    .filter((result) => {
      const key = `${result.kind}-${result.tmdbId ?? result.mbid}`
      return seen.has(key) ? false : (seen.add(key), true)
    })
  const hidden = pages?.reduce((sum, page) => sum + page.hidden, 0) ?? 0
  const filtered = hasFilters(view)
  const facts = [
    first && first.total !== null && (typed || filtered) ? `${first.total.toLocaleString()} ${first.total === 1 ? 'title' : 'titles'}` : null,
    first?.among ? `among the first ${first.among} ${typed ? 'with these words' : 'of the list'}` : null,
    hidden > 0 ? `${hidden} already in your library ${hidden === 1 ? 'is' : 'are'} hidden` : null,
  ].filter(Boolean)

  // The next page loads by itself when the end of the list comes near. The button stays for
  // a browser that does not tell when that is, and for the keyboard.
  const more = useRef<HTMLDivElement>(null)
  const { hasNextPage, isFetchingNextPage, fetchNextPage } = found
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

  const noFilters = { genre: undefined, year: undefined, rating: undefined }
  const nothing = !failure && !found.isPlaceholderData && shown?.length === 0

  return (
    <>
      <PageHeader
        title="Discover"
        description={
          isAdmin
            ? 'Find what is not in your library yet. Request it, or add it first to change its settings.'
            : 'Find what is not in your library yet, and request it.'
        }
      />
      <div role="group" aria-label="What to search" className="mb-4 inline-flex gap-1 rounded-xl bg-muted/60 p-1">
        {KINDS.map((option) => (
          <Button
            key={option}
            size="sm"
            variant={kind === option ? 'default' : 'ghost'}
            aria-pressed={kind === option}
            onClick={() => address(withKind({ ...view, words: text }, option))}
          >
            {LABEL[option]}
          </Button>
        ))}
      </div>
      <div className="relative mb-4 max-w-xl">
        <SearchIcon className="pointer-events-none absolute left-3 top-1/2 size-4 -translate-y-1/2 text-muted-foreground" />
        <Input
          type="search"
          aria-label={music ? 'Discover artists' : `Discover ${LABEL[kind].toLowerCase()}`}
          placeholder={music ? 'Discover artists…' : `Discover ${LABEL[kind].toLowerCase()}…`}
          autoFocus
          value={text}
          onChange={(e) => setDraft({ base: view.words, text: e.target.value })}
          className="h-11 rounded-xl pl-9 text-base"
        />
        {found.isFetching && !isFetchingNextPage && (
          <Loader2Icon className="absolute right-3 top-1/2 size-4 -translate-y-1/2 animate-spin text-muted-foreground" />
        )}
      </div>

      {!music && !notConfigured && (
        <>
          {!typed && (
            <div role="group" aria-label="List" className="mb-3 flex flex-wrap items-center gap-1">
              {listsOf(kind).map((option) => (
                <Button
                  key={option.value}
                  size="sm"
                  variant={list === option.value ? 'secondary' : 'ghost'}
                  aria-pressed={list === option.value}
                  onClick={() => change({ list: option.value })}
                >
                  {option.name}
                </Button>
              ))}
            </div>
          )}
          <div role="group" aria-label="Sort and filter" className="mb-3 flex flex-wrap items-center gap-2">
            <select aria-label="Order" className={selectClass} value={sort ?? ''} onChange={(e) => change({ sort: (e.target.value || undefined) as DiscoverSort | undefined })}>
              <option value="">{typed ? 'Best match first' : 'In the order of the list'}</option>
              {ORDERS.map((order) => (
                <option key={order.value} value={order.value}>
                  {order.value === 'newest' && list === 'upcoming' && !typed ? 'Next to come first' : order.name}
                </option>
              ))}
            </select>
            <select
              aria-label="Genre"
              className={`${selectClass} max-w-48`}
              value={genre ?? ''}
              onChange={(e) => change({ genre: e.target.value === '' ? undefined : Number(e.target.value) })}
            >
              <option value="">All genres</option>
              {genres.data?.genres.map((option) => (
                <option key={option.id} value={option.id}>
                  {option.name}
                </option>
              ))}
            </select>
            <YearRange key={kind} value={year} onChange={(next) => change({ year: next })} />
            <select aria-label="Lowest rating" className={selectClass} value={rating ?? ''} onChange={(e) => change({ rating: Number(e.target.value) || undefined })}>
              <option value="">Any rating</option>
              {[9, 8, 7, 6, 5].map((least) => (
                <option key={least} value={least}>
                  {least} or more
                </option>
              ))}
            </select>
            {filtered && (
              <Button size="sm" variant="ghost" onClick={() => change(noFilters)}>
                <XIcon /> Without filters
              </Button>
            )}
            <label className="ml-auto flex items-center gap-2 text-sm text-muted-foreground">
              <Switch checked={showOwned} onCheckedChange={setShowOwned} />
              Show what is in your library
            </label>
          </div>
          <p className="mb-5 min-h-5 text-sm text-muted-foreground" aria-live="polite">
            {!failure && facts.join(' · ')}
          </p>
        </>
      )}

      {notConfigured && (
        <EmptyState icon={KeyRoundIcon} title={failure.message.includes('refused') ? 'TMDB refused the API key' : 'Discover needs a TMDB API key'}>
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
        <EmptyState icon={SearchXIcon} title={typed ? 'The search did not work' : 'The list could not be loaded'}>
          {failure.message}
        </EmptyState>
      )}
      {music && !typed && (
        <EmptyState icon={SparklesIcon} title="Start typing to search">
          Artists and their albums come from MusicBrainz. An album you request joins the catalogue and stays there.
        </EmptyState>
      )}
      {nothing && !typed && list === 'recommended' && !filtered && (
        <EmptyState icon={SparklesIcon} title="Nothing to recommend yet">
          {(first?.basedOn ?? 0) === 0
            ? `This list is made from the ${LABEL[kind].toLowerCase()} you watched or requested. Watch or request a few and come back.`
            : showOwned
              ? 'TMDB recommends nothing new for what you watched.'
              : 'Everything TMDB recommends for what you watched is in the library already.'}
        </EmptyState>
      )}
      {nothing && (typed || filtered) && (
        <EmptyState icon={SearchXIcon} title={!filtered ? `Nothing found for “${query}”` : typed ? `Nothing found for “${query}” with these filters` : 'Nothing in this list fits these filters'}>
          {!filtered ? (
            'Check the spelling or try the original title.'
          ) : (
            <div className="mt-3 flex flex-wrap justify-center gap-2">
              {!typed && list !== 'popular' && <Button onClick={() => change({ list: 'popular' })}>Look in everything</Button>}
              <Button variant="outline" onClick={() => change(noFilters)}>
                Without filters
              </Button>
            </div>
          )}
        </EmptyState>
      )}
      {nothing && !typed && !filtered && list !== 'recommended' && !music && (
        <EmptyState icon={SparklesIcon} title="Nothing here">
          {hidden > 0 ? 'Everything in this list is in your library already.' : 'This list is empty now.'}
        </EmptyState>
      )}
      {!failure && shown && shown.length > 0 && (
        <div className={found.isPlaceholderData ? 'opacity-60 transition-opacity' : 'transition-opacity'}>
          <MediaGrid>
            {shown.map((result) => (
              <MediaCard
                key={`${result.kind}-${result.tmdbId ?? result.mbid}`}
                name={result.name}
                year={result.year}
                posterPath={result.posterPath}
                state={result.state}
                status={result.status}
                to={result.titleId ? `/titles/${result.titleId}` : result.tmdbId ? `/discover/${result.kind}/${result.tmdbId}` : undefined}
                detail={result.kind === 'music' ? (result.overview ?? undefined) : result.rating ? `★ ${result.rating.toFixed(1)}` : undefined}
                action={result.kind === 'music' ? <ArtistButton result={result} /> : <RequestButton result={result} isAdmin={isAdmin} />}
              />
            ))}
          </MediaGrid>
        </div>
      )}
      {kind === 'anime' && typed && <AnidbResults query={query} isAdmin={isAdmin} />}
      {!failure && count > 0 && hasNextPage && (
        <div ref={more} className="mt-8 flex justify-center">
          <Button variant="outline" disabled={isFetchingNextPage} onClick={() => void fetchNextPage()}>
            {isFetchingNextPage && <Loader2Icon className="animate-spin" />} Show more
          </Button>
        </div>
      )}
      <Credits className="mt-12" />
    </>
  )
}
