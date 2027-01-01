import { useStreaming } from '@/hooks/use-streaming'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import {
  ArrowLeftIcon,
  ChevronDownIcon,
  FileIcon,
  FolderInputIcon,
  Loader2Icon,
  PlusIcon,
  RefreshCwIcon,
  SlidersHorizontalIcon,
  Trash2Icon,
  XIcon,
} from 'lucide-react'
import { useState } from 'react'
import { Link, useNavigate, useParams, useSearchParams } from 'react-router-dom'
import { Albums } from '@/components/albums'
import { Episodes, WatchedButton } from '@/components/episodes'
import { ImportFiles } from '@/components/import-files'
import { TitleFileRules } from '@/components/file-rules'
import { TitleVersions } from '@/components/versions'
import { RenamePanel } from '@/components/rename-panel'
import { ReleasesPanel } from '@/components/releases-panel'
import { ReportProblem } from '@/components/report-problem'
import { SaveForLater } from '@/components/save-for-later'
import { FilmMoreButtons, FilmPlayButton, SeriesMoreButtons, SeriesPlayButton } from '@/components/series-play'
import { TitlePreferences } from '@/components/release-preferences'
import { Poster, StateBadge } from '@/components/media'
import { FetchedTitleFacts, FetchedTitleMore, PlayLinks } from '@/components/title-extras'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { Skeleton } from '@/components/ui/skeleton'
import { useCancelRequest, useRequestTitle } from '@/hooks/use-request'
import { toast } from 'sonner'
import { ApiError, api, imageUrl, type ItemState, type MediaRequest, type RequestScope, type TitleDetail, type User } from '@/lib/api'
import { formatBytes, formatRelative } from '@/lib/format'

const TODAY_ISO = new Date().toISOString().slice(0, 10)
import { selectClass } from '@/lib/styles'

const STATE_HELP: Record<ItemState, string> = {
  not_on_disk: 'In the catalogue. Request it to download the file.',
  wanted: 'AlphaReign is searching for a release.',
  downloading: 'A release is downloading.',
  on_disk: 'The file is on disk and ready to watch.',
  watched: 'Watched. The file will be removed when the delete delay has passed.',
  deleted: 'Watched, and the file was removed. Request it again to bring it back.',
  unavailable: 'No release could be found or fetched. AlphaReign keeps trying.',
}

/** How many episodes this request keeps ahead. Empty means the library's number. */
function KeepAhead({ request }: { request: MediaRequest }) {
  const queryClient = useQueryClient()
  const save = useMutation({
    mutationFn: (value: number | null) => api.setKeepAhead(request.id, value),
    onSuccess: () => {
      toast.success('Saved')
      for (const queryKey of [['requests'], ['title'], ['titles'], ['home']]) void queryClient.invalidateQueries({ queryKey })
    },
    onError: (error) => toast.error(error.message),
  })
  return (
    <label className="flex items-center gap-2 text-sm">
      Keep ahead
      <select
        className="h-8 rounded-lg border border-input bg-transparent px-2 text-sm outline-none focus-visible:border-ring focus-visible:ring-3 focus-visible:ring-ring/50 dark:bg-input/30"
        value={request.keepAhead ?? ''}
        disabled={save.isPending}
        onChange={(e) => save.mutate(e.target.value === '' ? null : Number(e.target.value))}
      >
        <option value="">Library default</option>
        {[1, 2, 3, 4, 5, 6, 8, 10, 13, 24].map((n) => (
          <option key={n} value={n}>
            {n} {n === 1 ? 'episode' : 'episodes'}
          </option>
        ))}
      </select>
    </label>
  )
}

/** What a series request asks for: every episode, only new ones, or chosen seasons; and the specials. */
function RequestScopeControl({ request, seasons, hasSpecials }: { request: MediaRequest; seasons: number[]; hasSpecials: boolean }) {
  const queryClient = useQueryClient()
  const save = useMutation({
    mutationFn: (scope: RequestScope) => api.setRequestScope(request.id, scope),
    onSuccess: () => {
      toast.success('Saved')
      for (const queryKey of [['requests'], ['title'], ['titles'], ['home']]) void queryClient.invalidateQueries({ queryKey })
    },
    onError: (error) => toast.error(error.message),
  })
  const current: RequestScope = { seasons: request.seasons, onlyNew: request.fromDate !== null, specials: request.specials }
  const mode = request.onlyItems ? 'items' : current.seasons ? 'seasons' : current.onlyNew ? 'new' : 'all'
  const chosen = current.seasons ?? seasons
  return (
    <div className="flex flex-wrap items-center gap-x-4 gap-y-2 text-sm">
      <label className="flex items-center gap-2">
        Fetch
        <select
          className={`${selectClass} h-8 w-auto`}
          value={mode}
          disabled={save.isPending}
          onChange={(e) => {
            const next = e.target.value
            save.mutate({ seasons: next === 'seasons' ? seasons : null, onlyNew: next === 'new', specials: current.specials })
          }}
        >
          {request.onlyItems && (
            <option value="items" disabled>
              Only the episodes you chose
            </option>
          )}
          <option value="all">Every episode</option>
          <option value="new">Only new episodes</option>
          {seasons.length > 1 && <option value="seasons">Chosen seasons</option>}
        </select>
      </label>
      {mode === 'seasons' && (
        <div role="group" aria-label="Seasons to fetch" className="flex flex-wrap gap-1">
          {seasons.map((season) => {
            const on = chosen.includes(season)
            return (
              <Button
                key={season}
                size="sm"
                variant={on ? 'secondary' : 'ghost'}
                aria-pressed={on}
                className="h-8 px-2.5"
                // The last season cannot be taken away: a request for no season is a cancelled request.
                disabled={save.isPending || (on && chosen.length === 1)}
                onClick={() => save.mutate({ ...current, seasons: on ? chosen.filter((s) => s !== season) : [...chosen, season] })}
              >
                {season}
              </Button>
            )
          })}
        </div>
      )}
      {hasSpecials && !request.onlyItems && (
        <label className="flex items-center gap-2">
          <input
            type="checkbox"
            checked={current.specials}
            disabled={save.isPending}
            onChange={(e) => save.mutate({ ...current, specials: e.target.checked })}
          />
          Specials too
        </label>
      )}
    </div>
  )
}

const SERIES_STATE_HELP: Record<string, string> = {
  jit: 'AlphaReign keeps the next episodes you have not watched on disk and removes each one after you watch it.',
  keep: 'Every aired episode is downloaded and kept.',
}

/** Remove a title from the catalogue. Asks once more, because files go too. */
function RemoveTitle({ titleId, name, hasFiles }: { titleId: number; name: string; hasFiles: boolean }) {
  const [asking, setAsking] = useState(false)
  const navigate = useNavigate()
  const queryClient = useQueryClient()
  const remove = useMutation({
    mutationFn: () => api.removeTitle(titleId),
    onSuccess: ({ freedBytes }) => {
      toast.success(freedBytes > 0 ? `Removed ${name} and freed ${formatBytes(freedBytes)}` : `Removed ${name}`)
      for (const queryKey of [['titles'], ['home'], ['requests'], ['search'], ['history'], ['downloads']]) {
        void queryClient.invalidateQueries({ queryKey })
      }
      navigate('/library')
    },
    onError: (error) => toast.error(error.message),
  })
  if (!asking) {
    return (
      <Button variant="ghost" className="text-destructive hover:text-destructive" onClick={() => setAsking(true)}>
        <Trash2Icon /> Remove from library
      </Button>
    )
  }
  return (
    <div
      role="alertdialog"
      aria-label={`Remove ${name}`}
      className="flex w-full flex-wrap items-center gap-2 rounded-lg border border-destructive/40 bg-destructive/10 px-3 py-2 text-sm"
    >
      <span className="min-w-0 flex-1">
        Remove {name} from AlphaReign? {hasFiles ? 'Its files are deleted from disk. ' : ''}Requests, downloads and history of it go too.
      </span>
      <Button variant="destructive" size="sm" disabled={remove.isPending} onClick={() => remove.mutate()}>
        {remove.isPending ? <Loader2Icon className="animate-spin" /> : <Trash2Icon />} Remove
      </Button>
      <Button variant="ghost" size="sm" disabled={remove.isPending} onClick={() => setAsking(false)}>
        Keep
      </Button>
    </div>
  )
}

/** Whether this title's files are kept, whatever its library does. */
function TitleRetention({ title, isAdmin, request }: { title: TitleDetail; isAdmin: boolean; request?: MediaRequest }) {
  const queryClient = useQueryClient()
  const save = useMutation({
    mutationFn: (retention: 'keep' | 'jit' | null) => api.setTitleRetention(title.id, retention),
    onSuccess: () => {
      for (const queryKey of [['title'], ['titles'], ['requests'], ['home']]) void queryClient.invalidateQueries({ queryKey })
    },
    onError: (error) => toast.error(error.message),
  })
  // Keep ahead belongs to a request, and only means something while files are removed after watching.
  const keepAhead = request && title.kind === 'series' && title.retention === 'jit'
  if (!isAdmin && !keepAhead) return null
  return (
    <div className="grid gap-3 rounded-xl border border-border/60 p-4">
      <div className="flex flex-wrap items-start justify-between gap-4">
        <div className="min-w-0 flex-1">
          <p className="text-sm font-medium">Files</p>
          <p className="text-xs text-muted-foreground">
            {isAdmin
              ? 'Keep this title’s files, or remove each one after it is watched. “As the library” follows the library’s choice, also when that changes.'
              : 'Each file of this title is removed after you have watched it.'}
          </p>
        </div>
        {isAdmin && (
          <select
            aria-label="Files of this title"
            className={`${selectClass} w-44`}
            value={title.ownRetention ?? ''}
            disabled={save.isPending}
            onChange={(e) => save.mutate(e.target.value === '' ? null : (e.target.value as 'keep' | 'jit'))}
          >
            <option value="">As the library</option>
            <option value="keep">Keep files</option>
            <option value="jit">Just-in-time</option>
          </select>
        )}
      </div>
      {keepAhead && request && (
        <div className="flex flex-wrap items-center justify-between gap-4">
          <p className="min-w-0 flex-1 text-xs text-muted-foreground">How many episodes you have not watched are kept on disk for you.</p>
          <KeepAhead request={request} />
        </div>
      )}
    </div>
  )
}

/**
 * The quality profile the title is searched by. “As the library” follows the library's profile,
 * also when that changes; a profile of its own stays when the title moves to another library.
 */
function TitleQuality({ title }: { title: TitleDetail }) {
  const queryClient = useQueryClient()
  const profiles = useQuery({ queryKey: ['quality-profiles'], queryFn: api.qualityProfiles, staleTime: 60_000 })
  const libraries = useQuery({ queryKey: ['libraries'], queryFn: api.libraries, staleTime: 60_000 })
  const save = useMutation({
    mutationFn: (id: number | null) => api.setTitleQualityProfile(title.id, id),
    onSuccess: () => {
      for (const queryKey of [['title'], ['titles'], ['quality-profiles']]) void queryClient.invalidateQueries({ queryKey })
    },
    onError: (error) => toast.error(error.message),
  })
  const all = profiles.data?.qualityProfiles ?? []
  const library = libraries.data?.libraries.find((one) => one.id === title.libraryId)
  const libraryProfile = all.find((profile) => profile.id === library?.qualityProfileId)
  if (all.length === 0) return null
  return (
    <div className="flex flex-wrap items-start justify-between gap-4 rounded-xl border border-border/60 p-4">
      <div className="min-w-0 flex-1">
        <p className="text-sm font-medium">Quality</p>
        <p className="text-xs text-muted-foreground">
          The qualities this title is searched for and upgraded to. “As the library” follows the library’s profile, also when that changes. Files on disk stay.
        </p>
      </div>
      <select
        aria-label="Quality profile of this title"
        className={`${selectClass} w-56`}
        value={title.ownQualityProfileId ?? ''}
        disabled={save.isPending}
        onChange={(e) => save.mutate(e.target.value === '' ? null : Number(e.target.value))}
      >
        <option value="">As the library{libraryProfile ? ` (${libraryProfile.name})` : ''}</option>
        {all.map((profile) => (
          <option key={profile.id} value={profile.id}>
            {profile.name}
          </option>
        ))}
      </select>
    </div>
  )
}

/**
 * The library a title is in. An admin can move it, with its files, to another library that holds its
 * kind. It is the first block of the title's settings: hidden until they are opened, as William
 * asked, and open by itself right after a title was added. It shows once the libraries are loaded,
 * also for a title in no library yet.
 */
function TitleLibrary({ title }: { title: TitleDetail }) {
  const queryClient = useQueryClient()
  const libraries = useQuery({ queryKey: ['libraries'], queryFn: api.libraries, staleTime: 60_000 })
  // A title with a quality profile of its own keeps it in the other library.
  const profiles = useQuery({ queryKey: ['quality-profiles'], queryFn: api.qualityProfiles, staleTime: 60_000 })
  const ownProfile = title.ownQualityProfileId
    ? (profiles.data?.qualityProfiles.find((profile) => profile.id === title.ownQualityProfileId)?.name ?? 'a profile of its own')
    : null
  const all = libraries.data?.libraries ?? []
  const current = all.find((library) => library.id === title.libraryId)
  // A series can be in a series library or an anime library.
  const fits = (kind: string) =>
    title.kind === 'movie' ? kind === 'movie' : title.kind === 'artist' ? kind === 'music' : kind === 'series' || kind === 'anime'
  const others = all.filter((library) => library.id !== title.libraryId && fits(library.kind))
  const [target, setTarget] = useState<number | null>(null)
  const chosen = others.find((library) => library.id === target) ?? others[0]
  const move = useMutation({
    mutationFn: (libraryId: number) => api.moveTitle(title.id, libraryId),
    onSuccess: () => {
      toast.success(`Moved ${title.name} to ${chosen?.name ?? 'the other library'}`)
      setTarget(null)
      for (const queryKey of [['title'], ['titles'], ['libraries'], ['requests'], ['home'], ['history']]) void queryClient.invalidateQueries({ queryKey })
    },
    onError: (error) => toast.error(error.message),
  })
  if (!libraries.data || others.length === 0) return null
  return (
    <div className="flex flex-wrap items-start justify-between gap-4 rounded-xl border border-border/60 p-4">
      <div className="min-w-0 flex-1">
        <p className="text-sm font-medium">Library: {current?.name ?? 'none yet'}</p>
        <p className="text-xs text-muted-foreground">
          {ownProfile
            ? `Move this title to another library. Its files go to that library’s folder, and from then on it follows that library’s preferences and choice to keep files. It keeps its own quality profile, ${ownProfile}.`
            : 'Move this title to another library. Its files go to that library’s folder, and from then on it follows that library’s quality, preferences and choice to keep files.'}
        </p>
      </div>
      <div className="flex flex-wrap items-center gap-2">
        <select
          aria-label={`Library to move ${title.name} to`}
          className={`${selectClass} w-44`}
          value={chosen?.id ?? ''}
          disabled={move.isPending}
          onChange={(e) => setTarget(Number(e.target.value))}
        >
          {others.map((library) => (
            <option key={library.id} value={library.id}>
              {library.name}
            </option>
          ))}
        </select>
        <Button variant="outline" size="sm" disabled={move.isPending || !chosen} onClick={() => chosen && move.mutate(chosen.id)}>
          {move.isPending ? <Loader2Icon className="animate-spin" /> : <FolderInputIcon />} Move
        </Button>
      </div>
    </div>
  )
}

/** The settings of one title. Closed until asked for, unless the title was just added to set it up. */
function TitleSettings({ title, startOpen, isAdmin, request }: { title: TitleDetail; startOpen: boolean; isAdmin: boolean; request?: MediaRequest }) {
  const count = title.preferences.length + title.required.length + title.forbidden.length + (title.ownRetention ? 1 : 0) + (title.ownQualityProfileId ? 1 : 0)
  const [open, setOpen] = useState(startOpen)
  const queryClient = useQueryClient()
  const refresh = useMutation({
    mutationFn: () => api.refreshTitle(title.id),
    onSuccess: ({ added }) => {
      toast.success(added > 0 ? `Refreshed: ${added} new` : 'Refreshed: nothing new')
      for (const queryKey of [['title'], ['titles'], ['home']]) void queryClient.invalidateQueries({ queryKey })
    },
    onError: (error) => toast.error(error.message),
  })
  return (
    <div className="mt-8 grid gap-3">
      <div>
        <Button variant="outline" size="sm" aria-expanded={open} onClick={() => setOpen(!open)}>
          <SlidersHorizontalIcon /> Settings for this title{count > 0 ? ` (${count})` : ''}
        </Button>
        {isAdmin && (
          <Button
            variant="ghost"
            size="sm"
            className="ml-2"
            title="Fetch the details again: new episodes or albums, dates and pictures"
            disabled={refresh.isPending}
            onClick={() => refresh.mutate()}
          >
            {refresh.isPending ? <Loader2Icon className="animate-spin" /> : <RefreshCwIcon />} Refresh
          </Button>
        )}
      </div>
      {open && (
        <>
          {isAdmin && <TitleLibrary title={title} />}
          {isAdmin && title.kind !== 'artist' && <TitleQuality title={title} />}
          {isAdmin && title.kind !== 'artist' && <TitleVersions titleId={title.id} />}
          {isAdmin && title.kind !== 'artist' && <TitleFileRules titleId={title.id} />}
          {request && (
            <div className="grid gap-2 rounded-xl border border-border/60 p-4">
              <div>
                <p className="text-sm font-medium">What your request fetches</p>
                <p className="text-xs text-muted-foreground">
                  Every episode, only the ones that air from now on, or the seasons you choose. Episodes you marked as watched are not fetched.
                </p>
              </div>
              <RequestScopeControl
                request={request}
                seasons={[...new Set(title.items.map((i) => i.seasonNumber ?? 0).filter((season) => season > 0))].sort((a, b) => a - b)}
                hasSpecials={title.items.some((i) => i.seasonNumber === 0)}
              />
            </div>
          )}
          {title.kind !== 'artist' && <TitleRetention title={title} isAdmin={isAdmin} request={request} />}
          {isAdmin && <TitlePreferences title={title} />}
        </>
      )}
    </div>
  )
}

/**
 * The releases of a movie and what can be done with its file. Closed at first: the list of
 * releases is long, and the rest of the page is below it. The releases are read when it is opened.
 */
function ManageFile({ itemId, state }: { itemId: number; state: ItemState }) {
  const [open, setOpen] = useState(false)
  return (
    <Card className="mt-10 bg-card/60 backdrop-blur">
      <CardHeader>
        <CardTitle>
          <button
            type="button"
            aria-expanded={open}
            className="flex w-full items-center justify-between gap-3 rounded-md text-left outline-none focus-visible:ring-2 focus-visible:ring-ring"
            onClick={() => setOpen(!open)}
          >
            Manage the file
            <ChevronDownIcon className={`size-4 text-muted-foreground transition-transform ${open ? 'rotate-180' : ''}`} />
          </button>
        </CardTitle>
        {!open && <CardDescription>Search for releases and choose one, replace the file, or delete it.</CardDescription>}
      </CardHeader>
      {open && (
        <CardContent>
          <ReleasesPanel itemId={itemId} state={state} kind="movie" />
        </CardContent>
      )}
    </Card>
  )
}

export function TitlePage({ user }: { user: User }) {
  // A title that was just added opens with its settings showing.
  const [searchParams] = useSearchParams()
  const setup = searchParams.get('setup') === '1'
  const id = Number(useParams().id)
  const title = useQuery({ queryKey: ['title', id], queryFn: () => api.title(id), enabled: Number.isInteger(id) })
  const requests = useQuery({ queryKey: ['requests', 'all'], queryFn: () => api.requests(user.role === 'admin') })
  const pending = useQuery({ queryKey: ['requests', 'pending'], queryFn: api.pendingRequests })
  const request = useRequestTitle()
  const cancel = useCancelRequest()
  const streaming = useStreaming()
  // The quality profile the title is searched by, shown beside the other facts.
  const qualityProfiles = useQuery({ queryKey: ['quality-profiles'], queryFn: api.qualityProfiles, staleTime: 60_000 })

  if (title.isPending) return <Skeleton className="h-96 w-full" />
  if (title.isError) {
    const missing = title.error instanceof ApiError && title.error.status === 404
    return (
      <div className="py-16 text-center">
        <h1 className="text-xl font-semibold">{missing ? 'This title is not in the catalogue' : 'Could not load the title'}</h1>
        {!missing && <p className="mt-2 text-sm text-muted-foreground">{title.error.message}</p>}
        <Button variant="outline" className="mt-6" render={<Link to="/library" />}>
          <ArrowLeftIcon /> Back to the library
        </Button>
      </div>
    )
  }

  const t = title.data.title
  const isSeries = t.kind === 'series'
  const isArtist = t.kind === 'artist'
  const profileName = qualityProfiles.data?.qualityProfiles.find((profile) => profile.id === t.qualityProfileId)?.name
  const item = t.items[0]
  // A series is summed up by its most active episode; a movie by its one item.
  const order: ItemState[] = ['downloading', 'wanted', 'on_disk', 'watched', 'unavailable', 'deleted', 'not_on_disk']
  const state: ItemState =
    isSeries || isArtist ? (order.find((candidate) => t.items.some((i) => i.state === candidate)) ?? 'not_on_disk') : (item?.state ?? 'not_on_disk')
  const episodesOnDisk = t.items.filter((i) => i.state === 'on_disk' || i.state === 'watched').length
  const titleRequests = requests.data?.requests.filter((r) => r.titleId === t.id) ?? []
  const mine = titleRequests.find((r) => r.userId === user.id)
  // An artist is not requested as a whole: albums are, one by one, in the list below.
  // A request of this person that waits for an admin.
  const waiting = pending.data?.requests.find((r) => r.titleId === t.id && r.userId === user.id)
  // It came with the import, and the server refuses to change it. So what would change it is not offered.
  const leftAlone = t.handsOff === 'title'
  const canRequest = (!mine || mine.onlyItems) && !waiting && !isArtist && !leftAlone
  const tmdbId = t.kind === 'artist' ? 0 : Number(t.externalIds.tmdb_movie ?? t.externalIds.tmdb_tv ?? 0)
  const extrasKind = t.kind === 'movie' ? 'movie' : 'series'
  const backdrop = imageUrl(t.backdropPath, 'w1280')
  const liveFiles = t.files.filter((f) => f.deletedAt === null)
  const pastFiles = t.files.filter((f) => f.deletedAt !== null)

  return (
    <article className="relative isolate">
      {backdrop && (
        <div className="pointer-events-none absolute -inset-x-4 -top-4 -z-10 h-96 overflow-hidden md:-top-6 lg:-inset-x-6" aria-hidden>
          <img src={backdrop} alt="" className="size-full object-cover opacity-25" />
          <div className="absolute inset-0 bg-gradient-to-b from-background/20 via-background/70 to-background" />
        </div>
      )}
      <Button variant="ghost" size="sm" className="-ml-2 mb-6" render={<Link to="/library" />}>
        <ArrowLeftIcon /> Library
      </Button>
      <div className="grid gap-8 md:grid-cols-[14rem_1fr]">
        <Poster path={t.posterPath} name={t.name} className="max-w-36 shadow-2xl shadow-black/40 md:max-w-56" />
        <div className="min-w-0">
          <h1 className="text-3xl font-semibold tracking-tight sm:text-4xl">{t.name}</h1>
          <p className="mt-2 flex flex-wrap items-center gap-x-3 gap-y-1 text-sm text-muted-foreground">
            {t.year && <span>{t.year}</span>}
            {t.runtimeMinutes ? <span>{t.runtimeMinutes} min</span> : null}
            {t.status && <span>{t.status}</span>}
            <Badge variant="outline">{t.retention === 'jit' ? 'Just-in-time' : 'Keep'}</Badge>
            {profileName && (
              <Badge variant="outline" title={t.ownQualityProfileId ? 'This title’s own quality profile' : 'The library’s quality profile'}>
                {profileName}
              </Badge>
            )}
          </p>

          <div className="mt-6 rounded-xl border border-border/60 bg-card/60 p-4 backdrop-blur">
            <div className="flex flex-wrap items-center gap-3">
              <StateBadge state={state} />
              <span className="text-sm text-muted-foreground">
                {isArtist
                  ? `${episodesOnDisk} of ${t.items.length} albums here. Request albums in the list below.`
                  : isSeries
                    ? mine
                      ? `${episodesOnDisk} ${episodesOnDisk === 1 ? 'episode' : 'episodes'} on disk. ${SERIES_STATE_HELP[t.retention]}`
                      : leftAlone
                        ? `${episodesOnDisk} ${episodesOnDisk === 1 ? 'episode' : 'episodes'} on disk.`
                        : 'Request the series to start downloading episodes.'
                    : mine && state === 'not_on_disk' && t.releaseDate && t.releaseDate > TODAY_ISO
                      ? `Requested. It comes out on ${t.releaseDate}; AlphaReign starts looking for it then.`
                      : item?.unplayable && !item.stateDetail && (state === 'on_disk' || state === 'watched')
                        ? `This file cannot be played: ${item.unplayable}. Delete it and search again under Manage the file.`
                        : (item?.stateDetail ?? STATE_HELP[state])}
              </span>
            </div>
            {t.handsOff && (
              <p className="mt-3 text-sm text-muted-foreground">
                {leftAlone ? 'It' : 'Some of its files'} came with the import from your other apps and {leftAlone ? 'is' : 'are'} left alone: nothing is changed,
                deleted or downloaded here.
              </p>
            )}
            {/* Row 1: what to do now (play, or ask for it), the strong buttons, with Play on Plex
                beside them in the quiet style. Row 2: the rest, all quiet. */}
            <div className="mt-4 flex flex-wrap items-center gap-2">
              {streaming && !isSeries && !isArtist && item && (item.state === 'on_disk' || item.state === 'watched') && !item.unplayable && (
                <FilmPlayButton itemId={item.id} name={t.name} />
              )}
              {streaming && isSeries && <SeriesPlayButton titleId={t.id} />}
              {canRequest && (
                <Button disabled={request.isPending} onClick={() => request.mutate({ titleId: t.id })}>
                  {request.isPending ? <Loader2Icon className="animate-spin" /> : <PlusIcon />}
                  {isSeries
                    ? 'Request series'
                    : state === 'deleted'
                      ? 'Request again'
                      : state === 'on_disk' || state === 'watched'
                        ? 'Add my request'
                        : 'Request'}
                </Button>
              )}
              {t.items.some((i) => i.state === 'on_disk' || i.state === 'watched') && <PlayLinks titleId={t.id} quiet />}
              {waiting && <span className="self-center text-sm text-muted-foreground">Your request waits for an admin.</span>}
            </div>
            <div className="mt-2 flex flex-wrap items-center gap-1 empty:hidden">
              {streaming && !isSeries && !isArtist && item && (item.state === 'on_disk' || item.state === 'watched') && !item.unplayable && (
                <FilmMoreButtons itemId={item.id} titleId={t.id} name={t.name} />
              )}
              {streaming && isSeries && <SeriesMoreButtons titleId={t.id} />}
              {mine && (
                <Button variant="ghost" disabled={cancel.isPending} onClick={() => cancel.mutate(mine.id)}>
                  {cancel.isPending ? <Loader2Icon className="animate-spin" /> : <XIcon />}
                  Cancel my request
                </Button>
              )}
              {!streaming && !isSeries && !isArtist && item && t.retention === 'jit' && (item.state === 'on_disk' || item.state === 'watched') && (
                <WatchedButton itemId={item.id} watched={item.state === 'watched'} label={t.name} withText />
              )}
              {tmdbId > 0 && <SaveForLater result={{ kind: extrasKind, tmdbId, name: t.name, year: t.year, posterPath: t.posterPath }} />}
              {!isSeries && !isArtist && item && (item.state === 'on_disk' || item.state === 'watched') && <ReportProblem itemId={item.id} label={t.name} />}
              {user.role === 'admin' && !t.handsOff && (
                <RemoveTitle titleId={t.id} name={t.name} hasFiles={t.items.some((i) => i.state === 'on_disk' || i.state === 'watched')} />
              )}
            </div>
            {titleRequests.length > 0 && (
              <p className="mt-3 text-xs text-muted-foreground">
                Requested by {titleRequests.map((r) => (r.userId === user.id ? 'you' : r.username)).join(', ')}.
                {t.retention === 'jit' &&
                  (isSeries
                    ? ' An episode is removed after everyone who requested it has watched it.'
                    : ' The file is removed after everyone who requested it has watched it.')}
              </p>
            )}
          </div>

          {t.overview && <p className="mt-6 max-w-3xl leading-relaxed text-muted-foreground">{t.overview}</p>}
          {tmdbId > 0 && <FetchedTitleFacts kind={extrasKind} tmdbId={tmdbId} />}
        </div>
      </div>

      {(user.role === 'admin' || (mine && isSeries)) && (
        <TitleSettings key={t.id} title={t} startOpen={setup} isAdmin={user.role === 'admin'} request={mine && isSeries ? mine : undefined} />
      )}
      {isSeries && <Episodes titleId={t.id} titleName={t.name} items={t.items} isAdmin={user.role === 'admin' && !leftAlone} />}
      {isArtist && <Albums titleId={t.id} items={t.items} />}

      {!isSeries && !isArtist && item && user.role === 'admin' && !t.handsOff && <ManageFile itemId={item.id} state={item.state} />}
      {!isArtist && user.role === 'admin' && t.libraryId !== null && !leftAlone && <ImportFiles titleId={t.id} items={t.items} files={t.files} />}
      {!isArtist && user.role === 'admin' && t.libraryId !== null && !t.handsOff && liveFiles.length > 0 && (
        <Card className="mt-10 bg-card/60 backdrop-blur">
          <CardHeader>
            <CardTitle>Folder and file names</CardTitle>
          </CardHeader>
          <CardContent>
            <RenamePanel scope="title" id={t.id} />
          </CardContent>
        </Card>
      )}

      {(liveFiles.length > 0 || pastFiles.length > 0) && (
        <Card className="mt-10 bg-card/60 backdrop-blur">
          <CardHeader>
            <CardTitle>Files</CardTitle>
          </CardHeader>
          <CardContent>
            <ul className="divide-y divide-border/60">
              {[...liveFiles, ...pastFiles].map((file) => (
                <li key={file.id} className="flex items-center gap-3 py-3 text-sm">
                  <FileIcon className="size-4 shrink-0 text-muted-foreground" aria-hidden />
                  <div className="min-w-0 flex-1">
                    <p className={`truncate font-mono text-xs ${file.deletedAt ? 'text-muted-foreground line-through' : ''}`}>{file.path}</p>
                    <p className="text-xs text-muted-foreground">
                      {[
                        file.quality,
                        formatBytes(file.sizeBytes),
                        file.anidbGroup && `group ${file.anidbGroup}`,
                        file.anidbEpisode && `AniDB episode ${file.anidbEpisode}`,
                      ]
                        .filter(Boolean)
                        .join(' · ')}
                      {file.deletedAt ? ` · removed ${formatRelative(file.deletedAt)}` : ` · added ${formatRelative(file.addedAt)}`}
                    </p>
                  </div>
                </li>
              ))}
            </ul>
          </CardContent>
        </Card>
      )}
      {tmdbId > 0 && <FetchedTitleMore kind={extrasKind} tmdbId={tmdbId} />}
    </article>
  )
}
