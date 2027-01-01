import { SeriesPlayButton } from '@/components/series-play'
import { useStreaming } from '@/hooks/use-streaming'
import { ReportProblem } from '@/components/report-problem'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { ChevronDownIcon, EyeIcon, EyeOffIcon, ListIcon, Loader2Icon, PlayIcon, SearchIcon, Trash2Icon } from 'lucide-react'
import { Link, useSearchParams } from 'react-router-dom'
import { useEffect, useState } from 'react'
import { toast } from 'sonner'
import { ReleasesPanel } from '@/components/releases-panel'
import { Button } from '@/components/ui/button'
import { api } from '@/lib/api'
import { formatBytes } from '@/lib/format'
import { StateBadge } from '@/components/media'
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card'
import type { Item } from '@/lib/api'

const today = () => new Date().toISOString().slice(0, 10)

/** Mark an item watched or not watched by hand. */
export function WatchedButton({ itemId, watched, label, withText }: { itemId: number; watched: boolean; label: string; withText?: boolean }) {
  const queryClient = useQueryClient()
  const toggle = useMutation({
    mutationFn: () => (watched ? api.markUnwatched(itemId) : api.markWatched(itemId)),
    onSuccess: () => {
      for (const queryKey of [['title'], ['titles'], ['home'], ['history'], ['title-play'], ['watch-home'], ['play-position'], ['watched']])
        void queryClient.invalidateQueries({ queryKey })
    },
    onError: (error) => toast.error(error.message),
  })
  return (
    <Button
      variant="ghost"
      size={withText ? 'default' : 'icon-sm'}
      aria-label={withText ? undefined : watched ? `Mark ${label} as not watched` : `Mark ${label} as watched`}
      title={watched ? 'Mark as not watched' : 'Mark as watched'}
      disabled={toggle.isPending}
      onClick={() => toggle.mutate()}
    >
      {watched ? <EyeOffIcon /> : <EyeIcon />}
      {withText && (watched ? 'Mark not watched' : 'Mark watched')}
    </Button>
  )
}

/** Search for what is missing, or delete the files, of a whole season or a whole series. */
function BulkActions({ titleId, season, missing, files, what }: { titleId: number; season?: number; missing: number; files: number; what: string }) {
  const queryClient = useQueryClient()
  const [asking, setAsking] = useState(false)
  const refresh = () => {
    for (const queryKey of [['title'], ['titles'], ['home'], ['history'], ['downloads']]) void queryClient.invalidateQueries({ queryKey })
  }
  const search = useMutation({
    mutationFn: () => api.searchTitle(titleId, { season }),
    onSuccess: ({ searching }) => {
      toast.success(searching === 0 ? 'Nothing is missing.' : `Searching for ${searching} ${searching === 1 ? 'episode' : 'episodes'}.`)
      refresh()
    },
    onError: (error) => toast.error(error.message),
  })
  const remove = useMutation({
    mutationFn: () => api.deleteTitleFiles(titleId, { season, searchAgain: false, block: false }),
    onSuccess: (data) => {
      toast.success(`Deleted ${data.files} ${data.files === 1 ? 'file' : 'files'} (${formatBytes(data.freedBytes)})`)
      setAsking(false)
      refresh()
    },
    onError: (error) => toast.error(error.message),
  })
  if (asking) {
    return (
      <div
        role="alertdialog"
        aria-label={`Delete the files of ${what}`}
        className="flex flex-wrap items-center gap-2 rounded-lg border border-destructive/40 bg-destructive/10 px-3 py-2 text-sm"
      >
        <span className="min-w-0 flex-1">
          Delete the {files} {files === 1 ? 'file' : 'files'} of {what} from disk?
        </span>
        <Button variant="destructive" size="sm" disabled={remove.isPending} onClick={() => remove.mutate()}>
          {remove.isPending ? <Loader2Icon className="animate-spin" /> : <Trash2Icon />} Delete
        </Button>
        <Button variant="ghost" size="sm" disabled={remove.isPending} onClick={() => setAsking(false)}>
          Keep
        </Button>
      </div>
    )
  }
  return (
    <div className="flex flex-wrap gap-2">
      <Button
        variant="outline"
        size="sm"
        disabled={search.isPending || missing === 0}
        title={`Search now for every aired episode of ${what} that has no file`}
        onClick={() => search.mutate()}
      >
        {search.isPending ? <Loader2Icon className="animate-spin" /> : <SearchIcon />} Search {missing > 0 ? `${missing} missing` : 'missing'}
      </Button>
      <Button variant="ghost" size="sm" className="text-destructive hover:text-destructive" disabled={files === 0} onClick={() => setAsking(true)}>
        <Trash2Icon /> Delete files
      </Button>
    </div>
  )
}

/** How many aired episodes have no file and none on its way, and how many have a file. */
function counts(episodes: Item[]) {
  const day = today()
  return {
    missing: episodes.filter((e) => e.airDate !== null && e.airDate <= day && ['not_on_disk', 'deleted', 'unavailable', 'wanted'].includes(e.state)).length,
    files: episodes.filter((e) => e.state === 'on_disk' || e.state === 'watched').length,
  }
}

function Season({
  titleId,
  titleName,
  number,
  episodes,
  open,
  isAdmin,
  split,
  watched,
  mark,
  marking,
  focus,
}: {
  /** An episode to show and mark (from a link such as Go to episode). */
  focus: number | null
  /** The seasons shown are not TMDB's own: actions that go by TMDB's season are left out. */
  split: boolean
  titleId: number
  titleName: string
  number: number
  episodes: Item[]
  open: boolean
  isAdmin: boolean
  /** The episodes the person has watched, by item id. */
  watched: Set<number>
  mark: (itemIds: number[], watched: boolean) => void
  marking: boolean
}) {
  const streaming = useStreaming()
  const [expanded, setExpanded] = useState(open)
  // The episode a link points at: scrolled into the middle of the page once the season is open.
  useEffect(() => {
    if (focus !== null && expanded && episodes.some((e) => e.id === focus)) {
      document.getElementById(`episode-${focus}`)?.scrollIntoView({ block: 'center' })
    }
  }, [focus, expanded, episodes])
  const [releasesFor, setReleasesFor] = useState<number | null>(null)
  const onDisk = episodes.filter((e) => e.state === 'on_disk' || e.state === 'watched').length
  const id = `season-${number}`
  const airedIds = episodes.filter((e) => e.airDate !== null && e.airDate <= today()).map((e) => e.id)
  const allWatched = airedIds.length > 0 && airedIds.every((episode) => watched.has(episode))
  const seen = airedIds.filter((episode) => watched.has(episode)).length
  return (
    <div className="border-b border-border/60 last:border-b-0">
      <button
        type="button"
        aria-expanded={expanded}
        aria-controls={id}
        onClick={() => setExpanded(!expanded)}
        className="flex w-full items-center gap-3 py-3 text-left outline-none focus-visible:ring-2 focus-visible:ring-ring"
      >
        <ChevronDownIcon className={`size-4 shrink-0 text-muted-foreground transition-transform ${expanded ? '' : '-rotate-90'}`} aria-hidden />
        <span className="flex-1 font-medium">{number === 0 ? 'Specials' : `Season ${number}`}</span>
        <span className="text-xs text-muted-foreground tabular-nums">
          {seen > 0 && `${seen} watched · `}
          {onDisk} of {episodes.length} on disk
        </span>
      </button>
      {/* The season's actions show also while it is folded: it can be searched, emptied or marked without opening it. */}
      {/* Row 1: play this season; row 2: the quiet rest, as on the title. */}
      {streaming && number > 0 && onDisk > 0 && (
        <div className="px-2 pb-1">
          <SeriesPlayButton titleId={titleId} season={number} size="sm" />
        </div>
      )}
      <div className="flex flex-wrap items-center gap-1 px-2 pb-2 empty:hidden">
        {isAdmin && !split && <BulkActions titleId={titleId} season={number} {...counts(episodes)} what={number === 0 ? 'the specials' : `season ${number}`} />}
        {airedIds.length > 0 && (
          <Button
            variant="ghost"
            size="sm"
            disabled={marking}
            title={
              allWatched
                ? 'Take the watched mark off every episode of this season'
                : 'Mark every aired episode of this season as watched by you. Watched episodes are not fetched.'
            }
            onClick={() => mark(airedIds, !allWatched)}
          >
            {allWatched ? <EyeOffIcon /> : <EyeIcon />} {allWatched ? 'Mark none as watched' : 'Mark all as watched'}
          </Button>
        )}
      </div>
      {expanded && (
        <ul id={id} className="pb-3">
          {episodes.map((episode) => {
            const aired = episode.airDate !== null && episode.airDate <= today()
            const label = episode.name ?? `Episode ${episode.episodeNumber}`
            return (
              <li
                key={episode.id}
                id={`episode-${episode.id}`}
                className={`rounded-lg px-2 py-1.5 text-sm hover:bg-muted/40 ${focus === episode.id ? 'bg-primary/10 ring-1 ring-primary/50' : ''}`}
              >
                <div className="flex items-center gap-3">
                  <span
                    className="w-8 shrink-0 text-right text-muted-foreground tabular-nums"
                    title={episode.altEpisode !== null ? `Episode ${episode.episodeNumber} of the whole series` : undefined}
                  >
                    {episode.altEpisode ?? episode.episodeNumber}
                  </span>
                  <div className="min-w-0 flex-1">
                    <p className={`truncate ${aired ? '' : 'text-muted-foreground'}`}>{label}</p>
                    {episode.unplayable && (episode.state === 'on_disk' || episode.state === 'watched') ? (
                      <p className="truncate text-xs text-destructive" title={episode.unplayable}>
                        This file cannot be played: {episode.unplayable}
                      </p>
                    ) : (
                      episode.stateDetail && <p className="truncate text-xs text-destructive">{episode.stateDetail}</p>
                    )}
                  </div>
                  <span className="hidden shrink-0 text-xs text-muted-foreground tabular-nums sm:inline">{episode.airDate ?? 'No date yet'}</span>
                  {aired ? (
                    // On a phone "Ready" gives way to the episode's name: the play button says as much.
                    <StateBadge
                      state={episode.state}
                      className={episode.state === 'on_disk' || episode.state === 'watched' ? 'hidden shrink-0 sm:inline-flex' : 'shrink-0'}
                    />
                  ) : (
                    <span className="shrink-0 text-xs text-muted-foreground">Not aired</span>
                  )}
                  {streaming && (episode.state === 'on_disk' || episode.state === 'watched') && !episode.unplayable && (
                    <Button
                      variant="ghost"
                      size="icon-sm"
                      aria-label={`Play ${label}`}
                      title="Play"
                      render={<Link to={`/watch/${episode.id}?name=${encodeURIComponent(`${titleName} · ${label}`)}`} />}
                    >
                      <PlayIcon />
                    </Button>
                  )}
                  {aired && (
                    <Button
                      variant="ghost"
                      size="icon-sm"
                      className={watched.has(episode.id) ? 'text-primary' : 'text-muted-foreground'}
                      aria-pressed={watched.has(episode.id)}
                      aria-label={watched.has(episode.id) ? `Mark ${label} as not watched` : `Mark ${label} as watched`}
                      title={watched.has(episode.id) ? 'Watched by you. Press to take the mark off.' : 'Mark as watched by you'}
                      disabled={marking}
                      onClick={() => mark([episode.id], !watched.has(episode.id))}
                    >
                      {watched.has(episode.id) ? <EyeIcon /> : <EyeOffIcon />}
                    </Button>
                  )}
                  {(episode.state === 'on_disk' || episode.state === 'watched') && <ReportProblem itemId={episode.id} label={label} compact />}
                  {isAdmin && aired && (
                    <Button
                      variant="ghost"
                      size="icon-sm"
                      aria-label={`Manage ${label}`}
                      aria-expanded={releasesFor === episode.id}
                      title="Delete, search or choose a release"
                      onClick={() => setReleasesFor(releasesFor === episode.id ? null : episode.id)}
                    >
                      <ListIcon />
                    </Button>
                  )}
                </div>
                {releasesFor === episode.id && (
                  <div className="mt-2 rounded-lg border border-border/60 bg-background/60 p-3">
                    <ReleasesPanel itemId={episode.id} state={episode.state} kind="episode" />
                  </div>
                )}
              </li>
            )
          })}
        </ul>
      )}
    </div>
  )
}

/** The seasons of a series, each a list of episodes with its file state. */
export function Episodes({ titleId, titleName, items, isAdmin }: { titleId: number; titleName: string; items: Item[]; isAdmin: boolean }) {
  const queryClient = useQueryClient()
  const watchedQuery = useQuery({ queryKey: ['watched', titleId], queryFn: () => api.watchedItems(titleId) })
  const watched = new Set(watchedQuery.data?.itemIds ?? [])
  const marker = useMutation({
    mutationFn: ({ itemIds, on }: { itemIds: number[]; on: boolean }) => api.markWatchedMany(titleId, itemIds, on),
    onSuccess: (data, { itemIds, on }) => {
      queryClient.setQueryData(['watched', titleId], { itemIds: data.itemIds })
      if (itemIds.length > 1) toast.success(on ? `Marked ${data.changed} as watched` : `Took the mark off ${data.changed}`)
      for (const queryKey of [['title'], ['titles'], ['home'], ['history'], ['requests'], ['title-play'], ['watch-home'], ['play-position']])
        void queryClient.invalidateQueries({ queryKey })
    },
    onError: (error) => toast.error(error.message),
  })
  const mark = (itemIds: number[], on: boolean) => marker.mutate({ itemIds, on })
  const airedIds = items.filter((e) => e.seasonNumber !== 0 && e.airDate !== null && e.airDate <= today()).map((e) => e.id)
  const allWatched = airedIds.length > 0 && airedIds.every((episode) => watched.has(episode))
  // TMDB lists some series, mostly anime, as one long season, while releases and other sites
  // count them in seasons. When TMDB also has that ordering, the list follows it.
  const split = items.some((item) => item.altSeason !== null)
  const seasons = new Map<number, Item[]>()
  for (const item of items) {
    const season = (split ? item.altSeason : null) ?? item.seasonNumber ?? 0
    seasons.set(season, [...(seasons.get(season) ?? []), item])
  }
  // The season that has something going on opens by itself; with nothing going on, the first one.
  const numbers = [...seasons.keys()].sort((a, b) => (a === 0 ? 1 : b === 0 ? -1 : a - b))
  const busy = numbers.find((n) => n > 0 && seasons.get(n)!.some((e) => e.state !== 'not_on_disk' && e.state !== 'deleted'))
  const [params] = useSearchParams()
  const focus = Number(params.get('episode')) || null
  const focused = items.find((item) => item.id === focus)
  const focusSeason = focused ? ((split ? focused.altSeason : null) ?? focused.seasonNumber ?? 0) : undefined
  const openSeason = focusSeason ?? busy ?? numbers.find((n) => n > 0)
  return (
    <Card className="mt-10 bg-card/60 backdrop-blur">
      <CardHeader className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <CardTitle>Episodes</CardTitle>
          {split && (
            <p className="mt-1 text-xs text-muted-foreground">
              TMDB lists this series as one long season. The seasons here are the ones releases use. Files are named by TMDB’s numbering.
            </p>
          )}
        </div>
        <div className="flex flex-wrap items-center gap-2">
          {airedIds.length > 0 && (
            <Button
              variant="ghost"
              size="sm"
              disabled={marker.isPending}
              title={
                allWatched
                  ? 'Take the watched mark off every episode'
                  : 'Mark every aired episode as watched by you. Watched episodes are not fetched: AlphaReign goes on from the first one you have not seen.'
              }
              onClick={() => mark(airedIds, !allWatched)}
            >
              {allWatched ? <EyeOffIcon /> : <EyeIcon />} {allWatched ? 'Mark none as watched' : 'Mark all as watched'}
            </Button>
          )}
          {isAdmin && (
            <BulkActions
              titleId={titleId}
              missing={counts(items.filter((item) => item.seasonNumber !== 0)).missing}
              files={counts(items).files}
              what="the whole series"
            />
          )}
        </div>
      </CardHeader>
      <CardContent>
        {numbers.map((number) => (
          <Season
            key={number}
            titleId={titleId}
            titleName={titleName}
            number={number}
            episodes={seasons.get(number)!}
            open={number === openSeason}
            focus={focus}
            isAdmin={isAdmin}
            split={split}
            watched={watched}
            mark={mark}
            marking={marker.isPending}
          />
        ))}
      </CardContent>
    </Card>
  )
}
