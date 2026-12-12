import { useQuery } from '@tanstack/react-query'
import { EyeOffIcon, ListChecksIcon, LibraryIcon, SearchIcon } from 'lucide-react'
import { useState } from 'react'
import { Link, useSearchParams } from 'react-router-dom'
import { LibraryBulkBar } from '@/components/library-bulk'
import { MediaCard, MediaGrid } from '@/components/media'
import { EmptyState, PageHeader } from '@/components/page'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Skeleton } from '@/components/ui/skeleton'
import { api, type Library, type LibraryKind, type TitleSummary } from '@/lib/api'
import { libraryViewParams, readLibraryView, type LibraryFilter, type LibraryView } from '@/lib/library-view'

type Filter = LibraryFilter

const FILTERS: { value: Filter; label: string }[] = [
  { value: 'all', label: 'All' },
  { value: 'on_disk', label: 'On disk' },
  { value: 'not_on_disk', label: 'Not on disk' },
]

// Libraries are listed by kind, then by name: Movies and Kids Movies stand together.
const KIND_ORDER: LibraryKind[] = ['movie', 'series', 'anime', 'music']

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
          detail={title.kind === 'series' ? `${title.episodesOnDisk} of ${title.episodeCount} on disk` : undefined}
          to={`/titles/${title.id}`}
          onSelect={selection ? () => selection.toggle(title.id) : undefined}
          selected={selection?.ids.has(title.id)}
        />
      ))}
    </MediaGrid>
  )
}

export function LibraryPage({ isAdmin }: { isAdmin: boolean }) {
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
  const show = (change: Partial<LibraryView>, keepHistory = false) => setParams(libraryViewParams({ ...view, ...change }), { replace: !keepHistory })
  const setFilter = (next: Filter) => show({ filter: next })
  const setWords = (next: string) => show({ words: next })
  // Choosing a library is a step of its own: Back goes to the one before.
  const setLibraryId = (id: number | null) => show({ library: libraries.find((library) => library.id === id)?.folder ?? null }, true)
  const [split, setSplit] = useState(readSplit)
  const all = titles.data?.titles ?? []
  const libraries: Library[] = [...(libraryList.data?.libraries ?? [])].sort(
    (a, b) => KIND_ORDER.indexOf(a.kind) - KIND_ORDER.indexOf(b.kind) || a.name.localeCompare(b.name),
  )
  // A library that was removed meanwhile is not a filter any more.
  const chosen = libraries.find((library) => library.folder === view.library) ?? null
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

  // A movie is on disk by its state; a series when at least one episode is.
  const onDisk = (t: TitleSummary) => (t.kind === 'series' ? t.episodesOnDisk > 0 : t.state === 'on_disk' || t.state === 'watched')
  const wanted = words.trim().toLowerCase()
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
          all.length > 0 && (
            <div className="flex flex-wrap items-center gap-2">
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
            <div role="group" aria-label="Show one library" className="flex flex-wrap gap-1">
              <Button size="sm" variant={chosen === null ? 'secondary' : 'ghost'} aria-pressed={chosen === null} onClick={() => setLibraryId(null)}>
                All libraries
              </Button>
              {libraries.map((library) => (
                <Button
                  key={library.id}
                  size="sm"
                  variant={chosen?.id === library.id ? 'secondary' : 'ghost'}
                  aria-pressed={chosen?.id === library.id}
                  onClick={() => setLibraryId(library.id)}
                >
                  {library.shownInAll === false && <EyeOffIcon aria-label="left out of All libraries" className="size-3.5 text-muted-foreground" />}
                  {library.name}
                  <span className="text-xs text-muted-foreground">{all.filter((t) => t.libraryId === library.id).length}</span>
                </Button>
              ))}
            </div>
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
