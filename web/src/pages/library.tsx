import { useQuery } from '@tanstack/react-query'
import { EyeOffIcon, ListChecksIcon, LibraryIcon, PlayIcon, SearchIcon } from 'lucide-react'
import { useDeferredValue, useMemo, useState, type ReactNode } from 'react'
import { Link, useSearchParams } from 'react-router-dom'
import { LibraryBulkBar } from '@/components/library-bulk'
import { LibrarySelector } from '@/components/library-selector'
import { useChosenLibrary } from '@/hooks/use-chosen-library'
import { MediaCard, MediaGrid } from '@/components/media'
import { EmptyState, PageHeader } from '@/components/page'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Skeleton } from '@/components/ui/skeleton'
import { WatchLibrary } from '@/components/watch-library'
import { useStreaming } from '@/hooks/use-streaming'
import { api, type Library, type TitleSummary } from '@/lib/api'
import { libraryViewParams, readLibraryView, type LibraryFilter, type LibraryView } from '@/lib/library-view'

const EMPTY_TITLES: TitleSummary[] = []

type Filter = LibraryFilter

const FILTERS: { value: Filter; label: string }[] = [
  { value: 'all', label: 'All' },
  { value: 'on_disk', label: 'On disk' },
  { value: 'not_on_disk', label: 'Not on disk' },
]

// Libraries are listed by kind, then by name: Movies and Kids Movies stand together.

// Whether the libraries are shown one under the other or as one list. Kept for the next visit.
const SPLIT_KEY = 'alphareign.library.split'

function readSplit(): boolean {
  try {
    return localStorage.getItem(SPLIT_KEY) !== 'no'
  } catch {
    return true
  }
}

/** What selecting needs: which titles are ticked, and how to tick or untick one. `null` while not selecting. */
type Selection = { ids: Set<number>; toggle: (id: number) => void } | null

function Titles({ titles, selection }: { titles: TitleSummary[]; selection: Selection }) {
  return (
    <MediaGrid>
      {titles.map((title) => (
        <MediaCard
          key={title.id}
          name={title.name}
          year={title.year}
          posterPath={title.posterPath}
          state={title.state}
          detail={
            title.kind === 'series'
              ? `${title.episodesOnDisk} of ${title.episodeCount} on disk`
              : title.kind === 'artist'
                ? `${title.episodesOnDisk} of ${title.episodeCount} ${title.episodeCount === 1 ? 'album' : 'albums'} on disk`
                : undefined
          }
          to={`/titles/${title.id}`}
          onSelect={selection ? () => selection.toggle(title.id) : undefined}
          selected={selection?.ids.has(title.id)}
        />
      ))}
    </MediaGrid>
  )
}

// Which of the two views the page opens with. Kept for the next visit.
const MODE_KEY = 'alphareign.library.mode'

function readMode(): 'watch' | 'catalogue' {
  try {
    return localStorage.getItem(MODE_KEY) === 'catalogue' ? 'catalogue' : 'watch'
  } catch {
    return 'watch'
  }
}

/**
 * One page with two views: what is here to watch, sorted and filtered, and the whole catalogue with the state of each title, where
 * several can be selected. Music, and a server that does not stream, have only the second.
 */
export function LibraryPage({ isAdmin }: { isAdmin: boolean }) {
  const streaming = useStreaming()
  const { libraries, chosen: remembered, choose } = useChosenLibrary()
  const [params, setParams] = useSearchParams()
  const [mode, setMode] = useState(readMode)
  const named = params.get('library')
  const chosen = named ? (libraries.find((library) => library.folder === named) ?? null) : remembered
  const possible = streaming && chosen?.kind !== 'music' && libraries.some((library) => library.kind !== 'music')
  const asked = params.get('view')
  const watching = possible && (asked ? asked !== 'catalogue' : !params.has('show') && mode === 'watch')
  const go = (next: 'watch' | 'catalogue') => {
    setMode(next)
    try {
      localStorage.setItem(MODE_KEY, next)
    } catch {
      // Without browser storage the choice holds for this visit.
    }
    const address = new URLSearchParams()
    for (const name of ['library', 'q']) {
      const value = params.get(name)
      if (value) address.set(name, value)
    }
    address.set('view', next)
    setParams(address, { replace: true })
  }
  const views = possible && (
    <div role="group" aria-label="What the page shows" className="flex gap-1 rounded-xl bg-muted/60 p-1">
      <Button size="sm" variant={watching ? 'default' : 'ghost'} aria-pressed={watching} onClick={() => go('watch')}>
        <PlayIcon /> To watch
      </Button>
      <Button size="sm" variant={watching ? 'ghost' : 'default'} aria-pressed={!watching} onClick={() => go('catalogue')}>
        <LibraryIcon /> Catalogue
      </Button>
    </div>
  )
  if (!watching) return <Catalogue isAdmin={isAdmin} views={views} />
  return (
    <>
      <PageHeader title="Library" description={chosen ? `What there is to watch in ${chosen.name}.` : 'What there is to watch.'} actions={views} />
      <WatchLibrary
        discover
        libraries={libraries}
        chosen={chosen}
        choose={(id) => {
          // Another library has its own sort and filters. Choosing one is a step of its own: Back goes to the one before.
          const address = new URLSearchParams()
          const folder = libraries.find((library) => library.id === id)?.folder
          if (folder) address.set('library', folder)
          setParams(address)
          choose(id)
        }}
      />
    </>
  )
}

function Catalogue({ isAdmin, views }: { isAdmin: boolean; views: ReactNode }) {
  // Selecting several titles to do one thing with all of them. Off: a card opens its title.
  const [selecting, setSelecting] = useState(false)
  const [picked, setPicked] = useState<Set<number>>(new Set())
  const toggle = (id: number) =>
    setPicked((before) => {
      const next = new Set(before)
      if (!next.delete(id)) next.add(id)
      return next
    })
  const setMany = (ids: number[], on: boolean) =>
    setPicked((before) => {
      const next = new Set(before)
      for (const id of ids) {
        if (on) next.add(id)
        else next.delete(id)
      }
      return next
    })
  const stopSelecting = () => {
    setSelecting(false)
    setPicked(new Set())
  }
  const titles = useQuery({ queryKey: ['titles'], queryFn: () => api.titles() })
  const libraryList = useQuery({ queryKey: ['libraries'], queryFn: api.libraries, staleTime: 60_000 })
  // The library shown, the filter and the words are kept in the address: a view can be
  // bookmarked, shared, reloaded and opened in a new tab.
  const [params, setParams] = useSearchParams()
  const view = readLibraryView(params)
  const { filter, words } = view
  const show = (change: Partial<LibraryView>, keepHistory = false) => {
    const next = libraryViewParams({ ...view, ...change })
    next.set('view', 'catalogue')
    setParams(next, { replace: !keepHistory })
  }
  const setFilter = (next: Filter) => show({ filter: next })
  const setWords = (next: string) => show({ words: next })
  // Choosing a library is a step of its own: Back goes to the one before.
  const remembered = useChosenLibrary()
  // The choice is also kept for the person: Home and this page open on the same library.
  const setLibraryId = (id: number | null) => {
    show({ library: libraries.find((library) => library.id === id)?.folder ?? null }, true)
    remembered.choose(id)
  }
  const [split, setSplit] = useState(readSplit)
  const all = titles.data?.titles ?? EMPTY_TITLES
  // In the person's order (the server sends it so: their own, else the admin's default).
  const libraries: Library[] = libraryList.data?.libraries ?? []
  // A library that was removed meanwhile is not a filter any more.
  // An address that names a library wins; else the library the person chose last.
  const chosen = view.library
    ? (libraries.find((library) => library.folder === view.library) ?? null)
    : (libraries.find((library) => library.id === remembered.chosen?.id) ?? null)
  // Libraries this person leaves out of "All libraries" (My settings): they open when chosen.
  const leftOut = libraries.filter((library) => library.shownInAll === false)
  const [withLeftOut, setWithLeftOut] = useState(false)
  const inView = (t: TitleSummary) => chosen !== null || withLeftOut || !leftOut.some((library) => library.id === t.libraryId)

  function changeSplit(next: boolean) {
    setSplit(next)
    try {
      localStorage.setItem(SPLIT_KEY, next ? 'yes' : 'no')
    } catch {
      // Without browser storage the choice holds for this visit.
    }
  }

  // A movie is on disk by its state; a series or an artist when at least one episode or album is.
  const onDisk = (t: TitleSummary) => (t.kind === 'series' || t.kind === 'artist' ? t.episodesOnDisk > 0 : t.state === 'on_disk' || t.state === 'watched')
  const libraryCounts = useMemo(() => {
    const counts = new Map<number, number>()
    for (const t of all) {
      if (t.libraryId !== null) counts.set(t.libraryId, (counts.get(t.libraryId) ?? 0) + 1)
    }
    return counts
  }, [all])
  const deferredWords = useDeferredValue(words)
  const wanted = deferredWords.trim().toLowerCase()
  const shown = all
    .filter((t) => filter === 'all' || (filter === 'on_disk' ? onDisk(t) : !onDisk(t)))
    .filter((t) => chosen === null || t.libraryId === chosen.id)
    .filter(inView)
    .filter((t) => wanted === '' || t.name.toLowerCase().includes(wanted))
  // One part for each library that has something to show, and one for titles in no library.
  const parts = [
    ...libraries.map((library) => ({ key: String(library.id), name: library.name, titles: shown.filter((t) => t.libraryId === library.id) })),
    { key: 'none', name: 'In no library', titles: shown.filter((t) => !libraries.some((library) => library.id === t.libraryId)) },
  ].filter((part) => part.titles.length > 0)
  const selection: Selection = selecting ? { ids: picked, toggle } : null
  // A title that was removed meanwhile is not selected any more.
  const selected = all.filter((title) => picked.has(title.id))
  const shownIds = shown.map((title) => title.id)
  const allShownPicked = shownIds.length > 0 && shownIds.every((id) => picked.has(id))
  const several = libraries.length > 1
  const showSplit = several && split && chosen === null

  return (
    <>
      <PageHeader
        title="Library"
        description={chosen ? `Every title in ${chosen.name}, on disk or not.` : 'Every title in the catalogue, on disk or not.'}
        actions={
          all.length === 0 ? (
            views
          ) : (
            <div className="flex flex-wrap items-center gap-2">
              {views}
              <Button
                size="sm"
                variant={selecting ? 'default' : 'outline'}
                aria-pressed={selecting}
                onClick={() => (selecting ? stopSelecting() : setSelecting(true))}
              >
                <ListChecksIcon /> {selecting ? 'Done selecting' : 'Select'}
              </Button>
              <div role="group" aria-label="Filter by file state" className="flex gap-1 rounded-xl bg-muted/60 p-1">
                {FILTERS.map((option) => (
                  <Button
                    key={option.value}
                    size="sm"
                    variant={filter === option.value ? 'default' : 'ghost'}
                    aria-pressed={filter === option.value}
                    onClick={() => setFilter(option.value)}
                  >
                    {option.label}
                  </Button>
                ))}
              </div>
            </div>
          )
        }
      />
      {(all.length > 8 || several) && all.length > 0 && (
        <div className="mb-6 flex flex-wrap items-center gap-3">
          <div className="relative min-w-56 flex-1 sm:max-w-sm">
            <SearchIcon className="pointer-events-none absolute left-3 top-1/2 size-4 -translate-y-1/2 text-muted-foreground" />
            <Input
              type="search"
              aria-label="Find in the library"
              placeholder={chosen ? `Find in ${chosen.name}…` : 'Find in the library…'}
              className="pl-9"
              value={words}
              onChange={(e) => setWords(e.target.value)}
            />
          </div>
          {several && (
            <LibrarySelector
              libraries={libraries}
              chosen={chosen}
              choose={setLibraryId}
              count={(library) => libraryCounts.get(library.id) ?? 0}
            />
          )}
          {several && chosen === null && (
            <div role="group" aria-label="How the libraries are shown" className="ml-auto flex gap-1 rounded-xl bg-muted/60 p-1">
              <Button size="sm" variant={split ? 'default' : 'ghost'} aria-pressed={split} onClick={() => changeSplit(true)}>
                By library
              </Button>
              <Button size="sm" variant={split ? 'ghost' : 'default'} aria-pressed={!split} onClick={() => changeSplit(false)}>
                Together
              </Button>
            </div>
          )}
        </div>
      )}
      {chosen === null && leftOut.length > 0 && (
        <p className="mb-4 flex flex-wrap items-center gap-2 text-sm text-muted-foreground">
          <EyeOffIcon className="size-4" />
          {withLeftOut
            ? `Showing ${leftOut.map((l) => l.name).join(' and ')} too.`
            : `${leftOut.map((l) => l.name).join(' and ')} ${leftOut.length === 1 ? 'is' : 'are'} left out of All libraries. Choose ${leftOut.length === 1 ? 'it' : 'one'} above to see ${leftOut.length === 1 ? 'it' : 'them'}.`}
          <Button size="sm" variant="ghost" aria-pressed={withLeftOut} onClick={() => setWithLeftOut(!withLeftOut)}>
            {withLeftOut ? 'Leave them out' : 'Show them too'}
          </Button>
          <Link to="/account" className="text-xs underline-offset-4 hover:underline">
            Change in My settings
          </Link>
        </p>
      )}
      {selecting && shown.length > 0 && (
        <div className="mb-4 flex flex-wrap items-center gap-3 text-sm text-muted-foreground">
          <span>Click a title to select it.</span>
          <Button size="sm" variant="ghost" onClick={() => setMany(shownIds, !allShownPicked)}>
            {allShownPicked ? `Unselect all ${shownIds.length} shown` : `Select all ${shownIds.length} shown`}
          </Button>
        </div>
      )}
      {titles.isPending && <Skeleton className="h-64 w-full" />}
      {titles.isError && <p className="text-sm text-destructive">Could not load the library: {titles.error.message}</p>}
      {titles.data && all.length === 0 && (
        <EmptyState icon={LibraryIcon} title="The catalogue is empty">
          Titles appear here when someone requests them.{' '}
          <Link to="/discover" className="text-primary underline-offset-4 hover:underline">
            Find something to watch
          </Link>
          .
        </EmptyState>
      )}
      {all.length > 0 && shown.length === 0 && (
        <EmptyState icon={LibraryIcon} title={chosen && wanted === '' && filter === 'all' ? `${chosen.name} is empty` : 'Nothing matches this filter'}>
          {chosen && wanted === '' && filter === 'all'
            ? 'Titles appear here when someone requests them into this library, or when an admin moves one here.'
            : 'Choose another filter to see the rest of the catalogue.'}
        </EmptyState>
      )}
      {shown.length > 0 && !showSplit && <Titles titles={shown} selection={selection} />}
      {shown.length > 0 && showSplit && (
        <div className="grid gap-10">
          {parts.map((part) => (
            <section key={part.key} aria-label={part.name}>
              <h2 className="mb-4 flex items-baseline gap-2 text-lg font-medium">
                {part.name}
                <span className="text-sm font-normal text-muted-foreground">
                  {part.titles.length} {part.titles.length === 1 ? 'title' : 'titles'}
                </span>
                {selecting && (
                  <Button
                    size="sm"
                    variant="ghost"
                    className="font-normal"
                    onClick={() =>
                      setMany(
                        part.titles.map((t) => t.id),
                        !part.titles.every((t) => picked.has(t.id)),
                      )
                    }
                  >
                    {part.titles.every((t) => picked.has(t.id)) ? 'Unselect these' : 'Select these'}
                  </Button>
                )}
              </h2>
              <Titles titles={part.titles} selection={selection} />
            </section>
          ))}
        </div>
      )}
      {selecting && selected.length > 0 && (
        <>
          {/* Room for the bar, so that it does not cover the last row. */}
          <div className="h-24" aria-hidden />
          <LibraryBulkBar selected={selected} libraries={libraries} isAdmin={isAdmin} onClear={() => setPicked(new Set())} />
        </>
      )}
    </>
  )
}
