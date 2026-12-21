import { ContinueWatching } from '@/components/continue-watching'
import { LibrarySelector } from '@/components/library-selector'
import { useChosenLibrary } from '@/hooks/use-chosen-library'
import { useStreaming } from '@/hooks/use-streaming'
import { SavedShelf } from '@/components/save-for-later'
import { useQuery } from '@tanstack/react-query'
import { CheckCircle2Icon, CircleDashedIcon, ClockIcon, CompassIcon, DatabaseIcon, HardDriveIcon, TagIcon } from 'lucide-react'
import { Link } from 'react-router-dom'
import { MediaCard, MediaGrid } from '@/components/media'
import { EmptyState, PageHeader } from '@/components/page'
import { HealthCard } from '@/components/health-card'
import { PendingRequests } from '@/components/pending-requests'
import { ProblemsCard } from '@/components/report-problem'
import { StatCard, StatRow } from '@/components/stat-card'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { Skeleton } from '@/components/ui/skeleton'
import { api, type HomeEntry, type HomeSummary, type User } from '@/lib/api'
import { formatBytes, formatDuration } from '@/lib/format'

function Shelf({ title, entries }: { title: string; entries: HomeEntry[] }) {
  if (entries.length === 0) return null
  return (
    <section className="mt-10">
      <h2 className="mb-4 text-lg font-medium">{title}</h2>
      <MediaGrid>
        {entries.map((entry) => (
          <MediaCard
            key={entry.requestId}
            name={entry.name}
            year={entry.year}
            posterPath={entry.posterPath}
            state={entry.state}
            detail={entry.kind === 'series' ? `${entry.episodesReady} ${entry.episodesReady === 1 ? 'episode' : 'episodes'} ready` : undefined}
            to={`/titles/${entry.titleId}`}
          />
        ))}
      </MediaGrid>
    </section>
  )
}

function SetupChecklist({ setup, streaming }: { setup: HomeSummary['setup']; streaming: boolean }) {
  const indexers = useQuery({ queryKey: ['indexers'], queryFn: api.indexers, enabled: !setup.usenetServer })
  const hasTorrentIndexer = (indexers.data?.indexers ?? []).some((i) => i.enabled && i.kind !== 'newznab')
  const steps = [
    { label: 'Create the admin account', done: true },
    { label: 'Add a library', done: setup.library },
    { label: 'Add a TMDB API key (Settings, General, Metadata)', done: setup.metadata },
    { label: 'Add an indexer', done: setup.indexer },
    { label: 'Add a Usenet server (or use a torrent indexer)', done: setup.usenetServer || hasTorrentIndexer },
    { label: streaming ? 'Watch in AlphaReign (or connect Plex or Jellyfin)' : 'Connect Plex or Jellyfin', done: streaming || setup.mediaServer },
  ]
  if (steps.every((step) => step.done)) return null
  return (
    <Card className="mt-6 bg-card/60 backdrop-blur">
      <CardHeader>
        <CardTitle>Get AlphaReign ready</CardTitle>
        <CardDescription>
          {steps.filter((s) => s.done).length} of {steps.length} steps done.{' '}
          <Link to="/welcome" className="text-primary underline-offset-4 hover:underline">
            Open the guide
          </Link>{' '}
          or do each one in{' '}
          <Link to="/settings" className="text-primary underline-offset-4 hover:underline">
            Settings
          </Link>
          .
        </CardDescription>
      </CardHeader>
      <CardContent>
        <ol className="grid gap-3">
          {steps.map((step) => (
            <li key={step.label} className="flex items-center gap-3 text-sm">
              {step.done ? (
                <CheckCircle2Icon className="size-5 text-emerald-500" aria-label="Done" />
              ) : (
                <CircleDashedIcon className="size-5 text-muted-foreground" aria-label="Not done" />
              )}
              <span className={step.done ? 'text-muted-foreground line-through' : ''}>{step.label}</span>
            </li>
          ))}
        </ol>
      </CardContent>
    </Card>
  )
}

export function HomePage({ user }: { user: User }) {
  const isAdmin = user.role === 'admin'
  const streaming = useStreaming()
  const { libraries, chosen, choose } = useChosenLibrary()
  const home = useQuery({ queryKey: ['home', chosen?.id ?? null], queryFn: () => api.home(chosen?.id) })
  const status = useQuery({ queryKey: ['system-status'], queryFn: api.systemStatus, refetchInterval: 30_000, enabled: isAdmin })
  const s = status.data
  const h = home.data
  const mine = new Set([...(h?.ready ?? []), ...(h?.arriving ?? [])].map((entry) => entry.titleId))
  const recent = (h?.recent ?? []).filter((entry) => !mine.has(entry.titleId))
  const nothing = h && h.ready.length + h.arriving.length + h.unavailable.length + h.recent.length === 0

  return (
    <>
      <PageHeader title={`Welcome, ${user.displayName ?? user.username}`} />
      <div className="mb-6">
        <LibrarySelector libraries={libraries} chosen={chosen} choose={choose} />
      </div>
      {streaming && <ContinueWatching library={chosen?.id ?? null} />}
      <PendingRequests isAdmin={isAdmin} />
      {isAdmin && <ProblemsCard />}

      {home.isPending && <Skeleton className="h-48 w-full" />}
      {home.isError && <p className="text-sm text-destructive">Could not load your requests: {home.error.message}</p>}
      {nothing && (
        <EmptyState icon={CompassIcon} title="You have not requested anything yet">
          <Link to="/discover" className="text-primary underline-offset-4 hover:underline">
            Find something to watch
          </Link>{' '}
          and it will show here while it arrives.
        </EmptyState>
      )}
      {h && (
        <>
          <Shelf title="Ready to watch" entries={h.ready} />
          <Shelf title="Arriving" entries={h.arriving} />
          <Shelf title="Unavailable" entries={h.unavailable} />
          <SavedShelf />
          {recent.length > 0 && (
            <section className="mt-10">
              <h2 className="mb-4 text-lg font-medium">New in the library</h2>
              <MediaGrid>
                {recent.map((entry) => (
                  <MediaCard
                    key={entry.titleId}
                    name={entry.name}
                    year={entry.year}
                    posterPath={entry.posterPath}
                    state={null}
                    detail={entry.kind === 'series' ? `${entry.items} new ${entry.items === 1 ? 'episode' : 'episodes'}` : undefined}
                    to={`/titles/${entry.titleId}`}
                  />
                ))}
              </MediaGrid>
            </section>
          )}
        </>
      )}

      {isAdmin && (
        <>
          {h && <SetupChecklist setup={h.setup} streaming={streaming} />}
          <div className="mt-10">
            <HealthCard />
          </div>
          <h2 className="mb-4 mt-10 text-lg font-medium">System</h2>
          <StatRow>
            <StatCard
              label="Free disk space"
              value={s && formatBytes(s.diskFreeBytes)}
              badge={
                <>
                  <HardDriveIcon /> of {s ? formatBytes(s.diskTotalBytes) : '…'}
                </>
              }
              note="In the media folder"
              detail={s?.mediaDir}
            />
            <StatCard
              label="Running for"
              value={s && formatDuration(s.uptimeSeconds)}
              badge={
                <>
                  <ClockIcon /> since the last start
                </>
              }
              note={s && `${s.os} ${s.arch}`}
              detail="The machine AlphaReign runs on"
            />
            <StatCard
              label="Version"
              value={s && s.version}
              badge={
                <>
                  <TagIcon /> build {s?.commit ?? '…'}
                </>
              }
              note="AlphaReign"
              detail="Your whole media stack, in one app"
            />
            <StatCard
              label="Database"
              value={s && formatBytes(s.databaseBytes)}
              badge={
                <>
                  <DatabaseIcon /> schema {s?.schemaVersion ?? '…'}
                </>
              }
              note="Catalogue, history and settings"
              detail={s?.dataDir}
            />
          </StatRow>
        </>
      )}
    </>
  )
}
