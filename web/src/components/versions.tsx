import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { Loader2Icon, PauseIcon, PlayIcon, RotateCcwIcon, Trash2Icon } from 'lucide-react'
import { useState } from 'react'
import { Link } from 'react-router-dom'
import { toast } from 'sonner'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Card, CardAction, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { versionsApi, type ConversionProfile, type VersionOwner, type VersionRow } from '@/lib/api'
import { formatBytes, formatDuration } from '@/lib/format'
import { selectClass } from '@/lib/styles'
import { estimateWords, stepWords, versionFacts, versionTitle, waitWords } from '@/lib/versions'

const STATE: Record<VersionRow['state'], { label: string; style: string }> = {
  waiting: { label: 'Waiting', style: 'bg-muted text-muted-foreground' },
  making: { label: 'Being made', style: 'bg-primary/15 text-primary' },
  ready: { label: 'Ready', style: 'bg-emerald-500/15 text-emerald-600 dark:text-emerald-400' },
  left: { label: 'Left alone', style: 'bg-muted text-muted-foreground' },
  failed: { label: 'Failed', style: 'bg-destructive/15 text-destructive' },
}

function useProfiles() {
  return useQuery({ queryKey: ['conversion-profiles'], queryFn: versionsApi.profiles, staleTime: 60_000 }).data?.profiles ?? []
}

function useRefresh() {
  const queryClient = useQueryClient()
  return () => {
    for (const queryKey of [['versions'], ['conversion-profiles']]) void queryClient.invalidateQueries({ queryKey })
  }
}

/** Convert what is there already: first the numbers, and nothing starts without the second press. */
function ConvertExisting({ of, profile }: { of: VersionOwner; profile: ConversionProfile }) {
  const [asked, setAsked] = useState(false)
  const refresh = useRefresh()
  const estimate = useQuery({
    queryKey: ['versions', 'estimate', of.kind, of.id, profile.id],
    queryFn: () => versionsApi.estimate(of, profile.id),
    enabled: asked,
    gcTime: 0,
  })
  const start = useMutation({
    mutationFn: () => versionsApi.convertExisting(of, profile.id),
    onSuccess: ({ files }) => {
      toast.success(`${files} ${files === 1 ? 'file waits' : 'files wait'} to be converted. Activity shows how far it is.`)
      setAsked(false)
      refresh()
    },
    onError: (error) => toast.error(error.message),
  })
  if (!asked) {
    return (
      <Button type="button" variant="outline" size="sm" onClick={() => setAsked(true)}>
        Convert existing files
      </Button>
    )
  }
  const numbers = estimate.data?.estimate
  const any = numbers ? numbers.files - numbers.native > 0 : false
  return (
    <div className="grid basis-full gap-2 rounded-lg bg-muted/40 p-3 text-sm">
      {estimate.isPending && <p className="text-muted-foreground">Counting the files…</p>}
      {estimate.isError && <p className="text-destructive">Could not count the files: {estimate.error.message}</p>}
      {numbers && estimateWords(numbers).map((line) => <p key={line}>{line}</p>)}
      {any && !profile.goOn && (
        <p className="text-xs text-muted-foreground">After the first five it stops, so that you can look at them. New files go first.</p>
      )}
      <div className="flex flex-wrap gap-2">
        {any && (
          <Button type="button" size="sm" disabled={start.isPending} onClick={() => start.mutate()}>
            {start.isPending && <Loader2Icon className="animate-spin" />} Start
          </Button>
        )}
        <Button type="button" size="sm" variant="ghost" onClick={() => setAsked(false)}>
          {any ? 'Cancel' : 'Close'}
        </Button>
      </div>
    </div>
  )
}

function ProfileChoice({
  of,
  chosen,
  disabled,
  onChange,
}: {
  of: VersionOwner
  chosen: number[]
  disabled: boolean
  onChange: (ids: number[]) => void
}) {
  const profiles = useProfiles()
  return (
    <ul className="grid gap-3">
      {profiles.map((profile) => {
        const on = chosen.includes(profile.id)
        return (
          <li key={profile.id} className="flex flex-wrap items-center justify-between gap-x-4 gap-y-2">
            <label className="flex items-center gap-2 text-sm">
              <input
                type="checkbox"
                className="size-4 accent-[var(--primary)]"
                checked={on}
                disabled={disabled}
                onChange={(e) => onChange(e.target.checked ? [...chosen, profile.id] : chosen.filter((id) => id !== profile.id))}
              />
              {profile.name}
            </label>
            {on && <ConvertExisting of={of} profile={profile} />}
          </li>
        )
      })}
    </ul>
  )
}

/** Which versions a library keeps beside its films. */
export function LibraryVersions({ libraryId }: { libraryId: number }) {
  const of: VersionOwner = { kind: 'libraries', id: libraryId }
  const refresh = useRefresh()
  const library = useQuery({ queryKey: ['versions', 'library', libraryId], queryFn: () => versionsApi.library(libraryId) })
  const save = useMutation({
    mutationFn: (ids: number[]) => versionsApi.setProfiles(of, ids),
    onSuccess: refresh,
    onError: (error) => toast.error(error.message),
  })
  if (!library.data) return null
  return (
    <div className="grid gap-3">
      <div>
        <p className="text-sm font-medium">Keep a version beside the original</p>
        <p className="text-xs text-muted-foreground">
          New files get it by themselves, while nobody watches. Each device then plays the one that suits it best. The original stays as it is, and the version
          needs space of its own. What the profiles do is under Quality.
        </p>
      </div>
      <ProfileChoice of={of} chosen={library.data.profileIds} disabled={save.isPending} onChange={(ids) => save.mutate(ids)} />
    </div>
  )
}

function Row({ row, withTitle }: { row: VersionRow; withTitle: boolean }) {
  const refresh = useRefresh()
  const [sure, setSure] = useState(false)
  const act = { onSuccess: refresh, onError: (error: Error) => toast.error(error.message) }
  const retry = useMutation({ mutationFn: () => versionsApi.retry(row.id), ...act })
  const remove = useMutation({ mutationFn: () => versionsApi.remove(row.id), ...act })
  const again = row.playFailed || row.state === 'failed' || row.state === 'left'
  const episode = row.seasonNumber != null && row.episodeNumber != null ? `S${row.seasonNumber} E${row.episodeNumber} · ` : ''
  return (
    <li className="flex flex-wrap items-center gap-x-3 gap-y-2 py-3 text-sm">
      <Badge variant="secondary" className={STATE[row.state].style}>
        {STATE[row.state].label}
      </Badge>
      <div className="min-w-0 flex-1 basis-52">
        <p className="truncate font-medium">
          {withTitle && row.titleId ? (
            <Link to={`/titles/${row.titleId}`} className="hover:underline">
              {versionTitle(row)}
            </Link>
          ) : withTitle ? (
            versionTitle(row)
          ) : (
            `${episode}${row.name}`
          )}
        </p>
        <p className="text-xs text-muted-foreground">{[withTitle ? row.name : null, versionFacts(row)].filter(Boolean).join(' · ')}</p>
        {row.reason && <p className={`text-xs ${row.state === 'failed' ? 'text-destructive' : 'text-muted-foreground'}`}>{row.reason}</p>}
        {row.playFailed && <p className="text-xs text-destructive">A device could not play it. The original is sent instead.</p>}
      </div>
      {again && (
        <Button variant="ghost" size="sm" disabled={retry.isPending} onClick={() => retry.mutate()}>
          <RotateCcwIcon /> {row.playFailed ? 'Use it again' : 'Try again'}
        </Button>
      )}
      {row.state === 'ready' &&
        (sure ? (
          <Button variant="destructive" size="sm" disabled={remove.isPending} onClick={() => remove.mutate()}>
            Remove this version? The original stays.
          </Button>
        ) : (
          <Button variant="ghost" size="sm" aria-label={`Remove the version ${row.name}`} onClick={() => setSure(true)}>
            <Trash2Icon />
          </Button>
        ))}
    </li>
  )
}

function Rows({ rows, withTitle = false }: { rows: VersionRow[]; withTitle?: boolean }) {
  const [all, setAll] = useState(false)
  const shown = all ? rows : rows.slice(0, 5)
  return (
    <>
      <ul className="divide-y divide-border/60">
        {shown.map((row) => (
          <Row key={row.id} row={row} withTitle={withTitle} />
        ))}
      </ul>
      {rows.length > shown.length && (
        <Button variant="ghost" size="sm" onClick={() => setAll(true)}>
          Show {rows.length - shown.length} more
        </Button>
      )}
    </>
  )
}

/** A title's own choice of versions, and those it has. */
export function TitleVersions({ titleId }: { titleId: number }) {
  const of: VersionOwner = { kind: 'titles', id: titleId }
  const refresh = useRefresh()
  const title = useQuery({ queryKey: ['versions', 'title', titleId], queryFn: () => versionsApi.title(titleId) })
  const save = useMutation({
    mutationFn: (ids: number[] | null) => versionsApi.setProfiles(of, ids),
    onSuccess: refresh,
    onError: (error) => toast.error(error.message),
  })
  if (!title.data) return null
  const { own, profileIds, versions } = title.data
  return (
    <div className="grid gap-3 rounded-xl border border-border/60 p-4">
      <div className="flex flex-wrap items-start justify-between gap-4">
        <div className="min-w-0 flex-1">
          <p className="text-sm font-medium">Versions beside the original</p>
          <p className="text-xs text-muted-foreground">
            A second file for devices that cannot play the original well, or a smaller one. The original stays as it is.
          </p>
        </div>
        <select
          aria-label="Versions of this title"
          className={`${selectClass} w-44`}
          value={own ? 'own' : ''}
          disabled={save.isPending}
          onChange={(e) => save.mutate(e.target.value === '' ? null : profileIds)}
        >
          <option value="">As the library</option>
          <option value="own">Its own choice</option>
        </select>
      </div>
      {(own || profileIds.length > 0) && (
        <ProfileChoice of={of} chosen={profileIds} disabled={save.isPending} onChange={(ids) => save.mutate(ids)} />
      )}
      {versions.length > 0 && <Rows rows={versions} />}
    </div>
  )
}

/** What is made now, what waits and why, and what came of the last ones. */
export function VersionsNow() {
  const refresh = useRefresh()
  const { data } = useQuery({ queryKey: ['versions', 'activity'], queryFn: versionsApi.activity, refetchInterval: 3000, retry: false })
  const act = { onSuccess: refresh, onError: (error: Error) => toast.error(error.message) }
  const pause = useMutation({ mutationFn: (paused: boolean) => versionsApi.pause(paused), ...act })
  const goOn = useMutation({ mutationFn: (id: number) => versionsApi.goOn(id), ...act })
  const cancel = useMutation({ mutationFn: (id: number) => versionsApi.cancelExisting(id), ...act })
  const [list, setList] = useState<'waiting' | 'ready' | 'left' | 'failed' | null>(null)
  if (!data) return null
  const count = (state: VersionRow['state']) => data.counts[state]?.files ?? 0
  if (Object.keys(data.counts).length === 0) return null
  const { making, progress } = data
  const work = making !== null || count('waiting') > 0
  const why = work ? waitWords(data.waitsFor) : null
  const tabs = (['waiting', 'ready', 'left', 'failed'] as const).filter((state) => count(state) > 0)
  return (
    <Card className="mb-6 bg-card/60 backdrop-blur">
      <CardHeader>
        <CardTitle>Versions beside the originals</CardTitle>
        <CardDescription>
          {count('ready') > 0 && `${count('ready')} ready, ${formatBytes(data.counts.ready?.bytes ?? 0)} · `}
          {count('waiting')} waiting. They are made one after another while nobody watches.
        </CardDescription>
        <CardAction>
          <Button variant={data.paused ? 'default' : 'outline'} size="sm" disabled={pause.isPending} onClick={() => pause.mutate(!data.paused)}>
            {data.paused ? <PlayIcon /> : <PauseIcon />} {data.paused ? 'Resume' : 'Pause'}
          </Button>
        </CardAction>
      </CardHeader>
      <CardContent className="grid gap-4">
        {making && progress && (
          <div className="text-sm">
            <div className="flex flex-wrap justify-between gap-x-4">
              <span className="min-w-0 font-medium">
                {stepWords(progress.step)} {versionTitle(making)}
              </span>
              <span className="text-muted-foreground tabular-nums">
                {Math.floor(progress.progress * 100)}%{!why && progress.speed ? ` · ${progress.speed.toFixed(1)}× real time` : ''}
                {!why && progress.step === 'convert' && progress.secondsLeft !== null ? ` · ${formatDuration(progress.secondsLeft)} left` : ''}
              </span>
            </div>
            <div className="mt-1.5 h-1.5 overflow-hidden rounded-full bg-muted">
              <div className={`h-full rounded-full ${why ? 'bg-muted-foreground/40' : 'bg-primary'}`} style={{ width: `${progress.progress * 100}%` }} />
            </div>
            <p className="mt-1 text-xs text-muted-foreground">{making.name}</p>
          </div>
        )}
        {why && <p className="text-sm text-muted-foreground">{why}</p>}
        {data.toLookAt.map((profile) => (
          <div key={profile.profileId} className="flex flex-wrap items-center justify-between gap-3 rounded-lg bg-muted/40 p-3 text-sm">
            <p className="min-w-0 flex-1 basis-64">
              The first five of “{profile.name}” are ready. Play one or two and see whether you like them; {profile.waiting} more wait for your word.
            </p>
            <div className="flex gap-2">
              <Button size="sm" disabled={goOn.isPending} onClick={() => goOn.mutate(profile.profileId)}>
                Go on
              </Button>
              <Button size="sm" variant="ghost" disabled={cancel.isPending} onClick={() => cancel.mutate(profile.profileId)}>
                Do not make them
              </Button>
            </div>
          </div>
        ))}
        {tabs.length > 0 && (
          <div>
            <div className="flex flex-wrap gap-1">
              {tabs.map((state) => (
                <Button
                  key={state}
                  size="sm"
                  variant={list === state ? 'secondary' : 'ghost'}
                  aria-expanded={list === state}
                  onClick={() => setList(list === state ? null : state)}
                >
                  {STATE[state].label} ({count(state)})
                </Button>
              ))}
            </div>
            {list && <Rows key={list} rows={data[list]} withTitle />}
          </div>
        )}
      </CardContent>
    </Card>
  )
}
