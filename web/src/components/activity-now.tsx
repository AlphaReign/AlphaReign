import { useMutation, useQuery } from '@tanstack/react-query'
import { CheckIcon, ChevronsUpIcon, CogIcon, DownloadIcon, GaugeIcon, Loader2Icon, TimerIcon, XIcon } from 'lucide-react'
import { Link } from 'react-router-dom'
import { toast } from 'sonner'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { StatCard, StatRow } from '@/components/stat-card'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { Skeleton } from '@/components/ui/skeleton'
import { api, type Download, type Job, type QueueSummary } from '@/lib/api'
import { formatBytes, formatDuration, formatRelative, humanize } from '@/lib/format'

export const ACTIVE_STATES: Download['state'][] = ['queued', 'downloading', 'verifying', 'repairing', 'unpacking', 'importing', 'paused']

export function isActive(download: Download) {
  return ACTIVE_STATES.includes(download.state)
}

/** The steps a download goes through, in order. Repair only shows when it happens. */
const STEPS: { state: Download['state']; label: string }[] = [
  { state: 'downloading', label: 'Download' },
  { state: 'verifying', label: 'Check' },
  { state: 'repairing', label: 'Repair' },
  { state: 'unpacking', label: 'Unpack' },
  { state: 'importing', label: 'Import' },
]

const NOW_LABEL: Partial<Record<Download['state'], string>> = {
  queued: 'Waiting for its turn',
  downloading: 'Downloading',
  verifying: 'Checking the files',
  repairing: 'Repairing damaged parts',
  unpacking: 'Unpacking',
  importing: 'Moving into the library',
  paused: 'Paused',
}

/** What each background job does, in plain words. */
const JOB_LABEL: Record<string, string> = {
  search_item: 'Searching the indexers for a release',
  download: 'Downloading a release',
  torrent_download: 'Downloading a torrent',
  anidb_identify: 'Asking AniDB about anime files',
  definitions_update: 'Fetching the newest torrent site definitions',
  subtitle_search: 'Looking for subtitles',
  subtitle_retry: 'Looking again for subtitles that were not there yet',
  library_scan: 'Looking through a library folder for files',
  notify: 'Sending a notification',
  torrent_seeding: 'Checking which torrents have seeded enough',
  import_download: 'Moving a finished download into the library',
  cancel_download: 'Stopping a download',
  watch_sync: 'Reading what was watched from Plex and Jellyfin',
  library_changed: 'Telling Plex and Jellyfin to rescan',
  lifecycle_sweep: 'Checking for watched files to delete',
  check_files: 'Checking that the files are still on disk',
  poll_feeds: 'Reading the newest releases of the indexers',
  refresh_series: 'Updating a series from TMDB',
  upgrade_search: 'Looking for better releases of kept files',
  housekeeping: 'Tidying old records',
}

export function jobLabel(kind: string) {
  return JOB_LABEL[kind] ?? humanize(kind)
}

function secondsLeft(download: Download): number | null {
  if (download.state !== 'downloading' || !download.speed || download.speed <= 0) return null
  return Math.max(0, (download.totalBytes - download.doneBytes) / download.speed)
}

/** The steps after the download, in the words the summary uses. */
const AFTER_STEPS: [Download['state'], string][] = [
  ['verifying', 'checking'],
  ['repairing', 'repairing'],
  ['unpacking', 'unpacking'],
  ['importing', 'moving into the library'],
]

/** "1 unpacking · 1 checking", or null when nothing is past its download. */
function stepsNow(summary?: QueueSummary): string | null {
  const parts = AFTER_STEPS.flatMap(([state, words]) => {
    const n = summary?.steps[state] ?? 0
    return n > 0 ? [`${n} ${words}`] : []
  })
  return parts.length > 0 ? parts.join(' · ') : null
}

/** Four numbers that answer "what is AlphaReign doing right now". */
export function ActivitySummary({ downloads, jobs }: { downloads: Download[]; jobs: Job[] }) {
  // The whole line: the list below shows only part of a long one.
  const summary = useQuery({ queryKey: ['downloads', 'summary'], queryFn: api.downloadsSummary, refetchInterval: 10_000 }).data?.summary
  const active = downloads.filter(isActive)
  const downloading = active.filter((d) => d.state === 'downloading')
  const speed = downloading.reduce((sum, d) => sum + (d.speed ?? 0), 0)
  const left = downloading.reduce((sum, d) => sum + Math.max(0, d.totalBytes - d.doneBytes), 0)
  const afterDownload = stepsNow(summary)
  const processing = summary
    ? AFTER_STEPS.reduce((sum, [state]) => sum + (summary.steps[state] ?? 0), 0)
    : active.filter((d) => ['verifying', 'repairing', 'unpacking', 'importing'].includes(d.state)).length
  const waitingDownloads = summary?.waiting ?? active.filter((d) => d.state === 'queued').length
  const atWork = summary
    ? Object.entries(summary.steps).reduce((sum, [state, n]) => (state === 'queued' || state === 'paused' ? sum : sum + (n ?? 0)), 0)
    : active.length
  const seeding = downloads.filter((d) => d.seeding).length
  const running = jobs.filter((j) => j.state === 'running').length
  const waiting = jobs.filter((j) => j.state === 'queued' && j.runAt <= Date.now() / 1000 + 5).length
  return (
    <div className="mb-6">
      <StatRow>
        <StatCard
          label="Downloads in progress"
          value={String(atWork)}
          badge={
            <>
              <DownloadIcon /> {summary?.steps.downloading ?? downloading.length} downloading
            </>
          }
          note={
            atWork === 0
              ? waitingDownloads > 0
                ? 'The next one starts in a moment'
                : 'Nothing right now'
              : afterDownload
                ? afterDownload[0].toUpperCase() + afterDownload.slice(1)
                : downloading.every((d) => d.protocol === 'torrent')
                  ? 'Fetching torrents'
                  : downloading.some((d) => d.protocol === 'torrent')
                    ? 'Fetching from Usenet and torrents'
                    : 'Fetching from Usenet'
          }
          detail={
            waitingDownloads > 0
              ? `${waitingDownloads} waiting${summary && summary.waitingBytes > 0 ? `, ${formatBytes(summary.waitingBytes)}` : ''}`
              : seeding > 0
                ? `${seeding} ${seeding === 1 ? 'torrent is' : 'torrents are'} seeding`
                : 'Request a title and it shows here'
          }
        />
        <StatCard
          label="Speed"
          value={speed > 0 ? `${formatBytes(speed)}/s` : '0'}
          badge={
            <>
              <GaugeIcon /> {((speed * 8) / 1_000_000).toFixed(0)} Mbit/s
            </>
          }
          note={speed > 0 ? 'Downloading now' : processing > 0 ? 'Checking and unpacking need no connection' : 'Idle'}
          detail="All connections together"
        />
        <StatCard
          label="Time left"
          value={
            summary?.usenetSecondsLeft && summary.usenetSecondsLeft > 0
              ? `about ${formatDuration(summary.usenetSecondsLeft)}`
              : speed > 0 && left > 0
                ? formatDuration(left / speed)
                : 'none'
          }
          badge={
            <>
              <TimerIcon /> {formatBytes(left + (summary?.waitingBytes ?? 0))} to go
            </>
          }
          note={
            summary?.usenetSecondsLeft && summary.usenetSecondsLeft > 0
              ? 'For the whole Usenet line, at the pace of the last downloads'
              : left > 0
                ? 'At the speed of this moment'
                : 'Nothing is waiting'
          }
          detail="With checking and unpacking; a rough guess"
        />
        <StatCard
          label="Background work"
          value={String(running)}
          badge={
            <>
              <CogIcon /> {waiting} waiting
            </>
          }
          note={running === 0 ? 'Idle' : 'Running now'}
          detail="Searches, imports and checks"
        />
      </StatRow>
    </div>
  )
}

function Steps({ download }: { download: Download }) {
  const at = STEPS.findIndex((s) => s.state === download.state)
  const steps = STEPS.filter((s) => s.state !== 'repairing' || download.state === 'repairing')
  return (
    <ol className="mt-3 flex flex-wrap items-center gap-x-1 gap-y-2 text-xs" aria-label="Steps of this download">
      {steps.map((step, index) => {
        const position = STEPS.findIndex((s) => s.state === step.state)
        const done = at > position
        const current = at === position
        return (
          <li key={step.state} className="flex items-center gap-1" aria-current={current ? 'step' : undefined}>
            {index > 0 && <span className={`h-px w-4 sm:w-8 ${done || current ? 'bg-primary/60' : 'bg-border'}`} />}
            <span
              className={`flex items-center gap-1 rounded-full px-2 py-0.5 ${
                current ? 'bg-primary/15 font-medium text-primary' : done ? 'text-emerald-600 dark:text-emerald-400' : 'text-muted-foreground'
              }`}
            >
              {done && <CheckIcon className="size-3" />}
              {current && <Loader2Icon className="size-3 animate-spin" />}
              {step.label}
            </span>
          </li>
        )
      })}
    </ol>
  )
}

function ActiveDownload({ download }: { download: Download }) {
  const cancel = useMutation({
    mutationFn: () => api.cancelDownload(download.id),
    onSuccess: () => toast.success('Download stopped. AlphaReign will look for another release.'),
    onError: (error) => toast.error(error.message),
  })
  const next = useMutation({
    mutationFn: () => api.downloadNext(download.id),
    onSuccess: () => toast.success('It is the next one to start'),
    onError: (error) => toast.error(error.message),
  })
  const downloading = download.state === 'downloading'
  const percent = download.totalBytes > 0 ? Math.min(100, (download.doneBytes / download.totalBytes) * 100) : 0
  const left = secondsLeft(download)
  return (
    <li className="rounded-xl border border-border/60 bg-background/40 p-4">
      <div className="flex items-start gap-3">
        <div className="min-w-0 flex-1">
          <Link to={`/titles/${download.titleId}`} className="font-medium hover:underline">
            {download.titleName}
          </Link>
          <p className="truncate font-mono text-xs text-muted-foreground">{download.name}</p>
        </div>
        <div className="shrink-0 text-right">
          <p className="text-lg font-semibold tabular-nums">{downloading ? `${percent.toFixed(percent < 10 ? 1 : 0)}%` : NOW_LABEL[download.state]}</p>
          {downloading && <p className="text-xs text-muted-foreground tabular-nums">{left === null ? 'starting' : `${formatDuration(left)} left`}</p>}
        </div>
        {download.state === 'queued' && !download.error && (
          <Button
            variant="ghost"
            size="icon"
            aria-label={`Download ${download.titleName} next`}
            title="Download this one next"
            disabled={next.isPending}
            onClick={() => next.mutate()}
          >
            {next.isPending ? <Loader2Icon className="animate-spin" /> : <ChevronsUpIcon />}
          </Button>
        )}
        <Button
          variant="ghost"
          size="icon"
          aria-label={`Stop the download of ${download.titleName}`}
          disabled={cancel.isPending}
          onClick={() => cancel.mutate()}
        >
          {cancel.isPending ? <Loader2Icon className="animate-spin" /> : <XIcon />}
        </Button>
      </div>
      <div
        role="progressbar"
        aria-label={`Download progress of ${download.titleName}`}
        aria-valuenow={Math.round(downloading ? percent : 100)}
        aria-valuemin={0}
        aria-valuemax={100}
        className="mt-3 h-2 overflow-hidden rounded-full bg-muted"
      >
        <div
          className={`h-full rounded-full ar-gradient transition-[width] duration-700 ${downloading || download.state === 'queued' ? '' : 'animate-pulse'}`}
          style={{
            width: `${download.state === 'queued' ? 0 : downloading ? percent : 100}%`,
          }}
        />
      </div>
      <div className="mt-2 flex flex-wrap items-center justify-between gap-2 text-xs text-muted-foreground tabular-nums">
        <span>
          {formatBytes(downloading ? download.doneBytes : download.totalBytes)}
          {downloading && ` of ${formatBytes(download.totalBytes)}`}
          {downloading && download.speed ? ` · ${formatBytes(download.speed)}/s` : ''}
        </span>
        <span>started {formatRelative(download.startedAt ?? download.createdAt)}</span>
      </div>
      {download.state === 'queued' && download.error && (
        <p className="mt-2 text-xs text-amber-600 dark:text-amber-400">Waiting: {download.error}. AlphaReign tries again in a few minutes.</p>
      )}
      <Steps download={download} />
    </li>
  )
}

/** Downloads that are moving now, with the step each one is at. */
export function NowDownloading({ downloads, loading }: { downloads: Download[]; loading: boolean }) {
  const active = downloads.filter(isActive)
  return (
    <Card className="mb-6 bg-card/60 backdrop-blur">
      <CardHeader>
        <CardTitle>Downloading now</CardTitle>
        <CardDescription>Each download with its step, speed and time left. Updates every second.</CardDescription>
      </CardHeader>
      <CardContent>
        {loading && <Skeleton className="h-24 w-full" />}
        {!loading && active.length === 0 && <p className="text-sm text-muted-foreground">Nothing is downloading. Request a title and it shows here.</p>}
        {active.length > 0 && (
          <ul className="grid gap-3">
            {active.map((download) => (
              <ActiveDownload key={download.id} download={download} />
            ))}
          </ul>
        )}
      </CardContent>
    </Card>
  )
}

/** Background jobs that run now or wait for a free worker. */
export function NowWorking({ jobs, loading }: { jobs: Job[]; loading: boolean }) {
  const soon = Date.now() / 1000 + 5
  const current = jobs.filter((j) => j.state === 'running' || (j.state === 'queued' && j.runAt <= soon))
  const retrying = jobs.filter((j) => j.state === 'queued' && j.runAt > soon && j.attempts > 0)
  const list = [...current, ...retrying]
  return (
    <Card className="mb-6 bg-card/60 backdrop-blur">
      <CardHeader>
        <CardTitle>Working on</CardTitle>
        <CardDescription>What AlphaReign does in the background right now.</CardDescription>
      </CardHeader>
      <CardContent>
        {loading && <Skeleton className="h-12 w-full" />}
        {!loading && list.length === 0 && <p className="text-sm text-muted-foreground">AlphaReign is idle.</p>}
        {list.length > 0 && (
          <ul className="divide-y divide-border/60">
            {list.map((job) => (
              <li key={job.id} className="flex items-center gap-3 py-3 text-sm">
                {job.state === 'running' ? (
                  <Loader2Icon className="size-4 shrink-0 animate-spin text-primary" />
                ) : (
                  <TimerIcon className="size-4 shrink-0 text-muted-foreground" />
                )}
                <div className="min-w-0 flex-1">
                  <p className="truncate font-medium">{jobLabel(job.kind)}</p>
                  {job.error && <p className="truncate text-xs text-destructive">Last try failed: {job.error}</p>}
                </div>
                <Badge variant="secondary" className={job.state === 'running' ? 'bg-primary/15 text-primary' : ''}>
                  {job.state === 'running' ? 'Running' : job.runAt > soon ? `Tries again ${formatRelative(job.runAt)}` : 'Waiting'}
                </Badge>
                <span className="hidden shrink-0 text-xs text-muted-foreground tabular-nums sm:inline">
                  {job.state === 'running' ? `started ${formatRelative(job.startedAt)}` : ''}
                </span>
              </li>
            ))}
          </ul>
        )}
      </CardContent>
    </Card>
  )
}

/** The number of downloads in progress, for the badge in the side bar. From the summary: the
 * whole list was fetched on every page only to be counted. */
export function useActiveDownloadCount(enabled: boolean) {
  const summary = useQuery({ queryKey: ['downloads', 'summary'], queryFn: api.downloadsSummary, enabled })
  return Object.values(summary.data?.summary.steps ?? {}).reduce((sum, n) => sum + (n ?? 0), 0)
}
