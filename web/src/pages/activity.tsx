import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { PauseIcon, PlayIcon } from 'lucide-react'
import { toast } from 'sonner'
import { ActivityIcon } from 'lucide-react'
import { Link, useSearchParams } from 'react-router-dom'
import { ActivitySummary, NowDownloading, NowWorking } from '@/components/activity-now'
import { jobLabel } from '@/lib/activity-utils'
import { Button } from '@/components/ui/button'
import { DropdownMenu, DropdownMenuContent, DropdownMenuGroup, DropdownMenuItem, DropdownMenuLabel, DropdownMenuTrigger } from '@/components/ui/dropdown-menu'
import { DownloadsCard } from '@/components/downloads-card'
import { BlocklistCard } from '@/components/blocklist-card'
import { EmptyState, PageHeader } from '@/components/page'
import { MissingCard } from '@/components/missing-card'
import { NightSearchCard } from '@/components/night-search-card'
import { NowPlaying } from '@/components/now-playing'
import { PendingRequests } from '@/components/pending-requests'
import { ProblemsCard } from '@/components/report-problem'
import { VersionsNow } from '@/components/versions'
import { Badge } from '@/components/ui/badge'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { Skeleton } from '@/components/ui/skeleton'
import { api, type Job } from '@/lib/api'
import { formatDuration, formatRelative, humanize } from '@/lib/format'
import { useAdvanced } from '@/hooks/use-advanced'

const STATE_STYLE: Record<Job['state'], string> = {
  queued: 'bg-muted text-muted-foreground',
  running: 'bg-primary/15 text-primary',
  done: 'bg-emerald-500/15 text-emerald-600 dark:text-emerald-400',
  failed: 'bg-destructive/15 text-destructive',
  cancelled: 'bg-muted text-muted-foreground',
}

const STATE_LABEL: Record<Job['state'], string> = {
  queued: 'Waiting',
  running: 'Running',
  done: 'Done',
  failed: 'Failed',
  cancelled: 'Cancelled',
}

const TABS = [
  { value: 'now', label: 'Now' },
  { value: 'downloads', label: 'Downloads' },
  { value: 'missing', label: 'Missing' },
  { value: 'night', label: 'Night search' },
  { value: 'blocklist', label: 'Blocklist' },
  { value: 'history', label: 'History' },
  { value: 'jobs', label: 'Jobs' },
] as const

type Tab = (typeof TABS)[number]['value']

/** Stop every download where it is, for good or for a time, and start them again. */
function PauseDownloads() {
  const queryClient = useQueryClient()
  const settings = useQuery({ queryKey: ['settings'], queryFn: api.settings })
  const paused = settings.data?.settings.some((s) => s.key === 'downloads.paused' && s.value === true) ?? false
  const pause = useMutation({
    mutationFn: (minutes?: number) => api.pauseDownloads(!paused, minutes),
    onSuccess: ({ paused: now, until }) => {
      void queryClient.invalidateQueries({ queryKey: ['settings'] })
      toast.success(!now ? 'Downloads go on' : until ? `Downloads are paused and go on ${formatRelative(until)}` : 'Downloads are paused')
    },
    onError: (error) => toast.error(error.message),
  })
  if (!settings.data) return null
  if (paused) {
    return (
      <Button size="sm" disabled={pause.isPending} onClick={() => pause.mutate(undefined)}>
        <PlayIcon /> Resume downloads
      </Button>
    )
  }
  return (
    <DropdownMenu>
      <DropdownMenuTrigger
        render={
          <Button variant="outline" size="sm" disabled={pause.isPending}>
            <PauseIcon /> Pause downloads
          </Button>
        }
      />
      <DropdownMenuContent align="end" className="w-56">
        <DropdownMenuGroup>
          <DropdownMenuLabel>Pause every download</DropdownMenuLabel>
          <DropdownMenuItem onClick={() => pause.mutate(60)}>For 1 hour</DropdownMenuItem>
          <DropdownMenuItem onClick={() => pause.mutate(8 * 60)}>For 8 hours</DropdownMenuItem>
          <DropdownMenuItem onClick={() => pause.mutate(undefined)}>Until I resume them</DropdownMenuItem>
        </DropdownMenuGroup>
      </DropdownMenuContent>
    </DropdownMenu>
  )
}

export function ActivityPage() {
  // The tab is kept in the address, so a link can open the blocklist: /activity?tab=blocklist.
  const [params, setParams] = useSearchParams()
  const tab: Tab = TABS.find((option) => option.value === params.get('tab'))?.value ?? 'now'
  const setTab = (value: Tab) => setParams(value === 'now' ? {} : { tab: value }, { replace: true })
  // The list of background jobs is for finding faults; it shows with the advanced options.
  const [advanced] = useAdvanced()
  const tabs = TABS.filter((option) => option.value !== 'jobs' || advanced || tab === 'jobs')
  const jobs = useQuery({ queryKey: ['jobs'], queryFn: api.jobs })
  const history = useQuery({ queryKey: ['history'], queryFn: api.history })
  const downloads = useQuery({
    queryKey: ['downloads'],
    queryFn: api.downloads,
  })
  const downloadList = downloads.data?.downloads ?? []
  const jobList = jobs.data?.jobs ?? []
  return (
    <>
      <PageHeader title="Activity" description="What AlphaReign is doing now and what it has done." actions={<PauseDownloads />} />
      <PendingRequests isAdmin />
      <ProblemsCard />
      <ActivitySummary downloads={downloadList} jobs={jobList} />
      <div role="tablist" aria-label="Activity sections" className="mb-6 inline-flex flex-wrap gap-1 rounded-xl bg-muted/60 p-1">
        {tabs.map((option) => (
          <Button
            key={option.value}
            role="tab"
            aria-selected={tab === option.value}
            size="sm"
            variant={tab === option.value ? 'default' : 'ghost'}
            onClick={() => setTab(option.value)}
          >
            {option.label}
          </Button>
        ))}
      </div>
      {tab === 'now' && (
        <>
          <NowPlaying />
          <NowDownloading downloads={downloadList} loading={downloads.isPending} />
          <VersionsNow />
          <NowWorking jobs={jobList} loading={jobs.isPending} />
        </>
      )}
      {tab === 'missing' && <MissingCard />}
      {tab === 'night' && <NightSearchCard />}
      {tab === 'blocklist' && <BlocklistCard />}
      {tab === 'downloads' && (
        <>
          <DownloadsCard />
        </>
      )}
      {tab === 'history' && (
        <>
          <Card className="mb-6 bg-card/60 backdrop-blur">
            <CardHeader>
              <CardTitle>History</CardTitle>
              <CardDescription>Requests, viewing and deletions, newest first.</CardDescription>
            </CardHeader>
            <CardContent>
              {history.isPending && <Skeleton className="h-24 w-full" />}
              {history.isError && <p className="text-sm text-destructive">Could not load history: {history.error.message}</p>}
              {history.data && history.data.history.length === 0 && <p className="text-sm text-muted-foreground">Nothing has happened yet.</p>}
              {history.data && history.data.history.length > 0 && (
                <ul className="divide-y divide-border/60">
                  {history.data.history.map((entry) => (
                    <li key={entry.id} className="flex items-center gap-3 py-3 text-sm">
                      <Badge variant="secondary">{humanize(entry.kind)}</Badge>
                      <span className="min-w-0 flex-1 truncate">
                        {entry.titleId ? (
                          <Link to={`/titles/${entry.titleId}`} className="hover:underline">
                            {entry.message}
                          </Link>
                        ) : (
                          entry.message
                        )}
                      </span>
                      <span className="shrink-0 text-xs text-muted-foreground">
                        {entry.username && `${entry.username} · `}
                        {formatRelative(entry.at)}
                      </span>
                    </li>
                  ))}
                </ul>
              )}
            </CardContent>
          </Card>
        </>
      )}
      {tab === 'jobs' && (
        <div className="grid gap-6 lg:grid-cols-3">
          <Card className="bg-card/60 backdrop-blur lg:col-span-2">
            <CardHeader>
              <CardTitle>Recent jobs</CardTitle>
              <CardDescription>The last 100 background jobs, newest first. Updates live.</CardDescription>
            </CardHeader>
            <CardContent>
              {jobs.isPending && <Skeleton className="h-32 w-full" />}
              {jobs.isError && <p className="text-sm text-destructive">Could not load jobs: {jobs.error.message}</p>}
              {jobs.data && jobs.data.jobs.length === 0 && (
                <EmptyState icon={ActivityIcon} title="No jobs yet">
                  Jobs show here as soon as AlphaReign runs one.
                </EmptyState>
              )}
              {jobs.data && jobs.data.jobs.length > 0 && (
                <ul className="divide-y divide-border/60">
                  {jobs.data.jobs.map((job) => (
                    <li key={job.id} className="flex items-center gap-3 py-3 text-sm">
                      <Badge variant="secondary" className={STATE_STYLE[job.state]}>
                        {STATE_LABEL[job.state]}
                      </Badge>
                      <div className="min-w-0 flex-1">
                        <p className="truncate font-medium">{jobLabel(job.kind)}</p>
                        {job.error && <p className="truncate text-xs text-destructive">{job.error}</p>}
                      </div>
                      <span className="shrink-0 text-xs text-muted-foreground tabular-nums">
                        {job.attempts > 1 && `try ${job.attempts} of ${job.maxAttempts} · `}
                        {formatRelative(job.finishedAt ?? job.startedAt ?? job.runAt)}
                      </span>
                    </li>
                  ))}
                </ul>
              )}
            </CardContent>
          </Card>
          <Card className="bg-card/60 backdrop-blur">
            <CardHeader>
              <CardTitle>Scheduled</CardTitle>
              <CardDescription>Work that repeats.</CardDescription>
            </CardHeader>
            <CardContent>
              {jobs.isPending && <Skeleton className="h-16 w-full" />}
              <ul className="grid gap-4">
                {jobs.data?.schedules.map((schedule) => (
                  <li key={schedule.kind} className="text-sm">
                    <p className="font-medium">{jobLabel(schedule.kind)}</p>
                    <p className="text-xs text-muted-foreground">
                      Every {formatDuration(schedule.intervalSecs)} · next {formatRelative(schedule.nextRunAt)}
                    </p>
                  </li>
                ))}
              </ul>
            </CardContent>
          </Card>
        </div>
      )}
    </>
  )
}
