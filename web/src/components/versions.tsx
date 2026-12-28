import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { Loader2Icon, PauseIcon, PlayIcon, RotateCcwIcon, Trash2Icon } from 'lucide-react'
import { useState } from 'react'
import { Link } from 'react-router-dom'
import { toast } from 'sonner'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Card, CardAction, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { versionsApi, type ConversionProfile, type VersionActivity, type VersionEstimate, type VersionOwner, type VersionRow } from '@/lib/api'
import { formatBytes, formatDuration } from '@/lib/format'
import { selectClass } from '@/lib/styles'
import { estimateWords, known, rangeWords, sourceWords, stepWords, versionFacts, versionTitle, waitWords } from '@/lib/versions'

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

/** The numbers before files are converted. A few of the files are tried meanwhile, and the numbers follow. */
function useEstimate(key: unknown[], load: () => Promise<{ estimate: VersionEstimate }>, test: () => Promise<unknown>, enabled: boolean) {
  return useQuery({
    queryKey: ['versions', 'estimate', ...key],
    queryFn: async ({ client, queryKey }) => {
      // Asked for the first time: the test begins with it.
      if (client.getQueryData(queryKey) === undefined) await test()
      return load()
    },
    enabled,
    gcTime: 0,
    staleTime: 0,
    refetchInterval: (query) => (query.state.data?.estimate.testing ? 1500 : false),
  })
}

/** Files that would be converted: first the numbers, and nothing starts without the second press. */
function AskFirst({
  label,
  name,
  goOn,
  load,
  test,
  start,
  id,
}: {
  label: string
  /** Of the profile. */
  name: string
  /** The first five were looked at already. */
  goOn: boolean
  id: unknown[]
  load: () => Promise<{ estimate: VersionEstimate }>
  test: () => Promise<unknown>
  start: () => Promise<{ files: number }>
}) {
  const [asked, setAsked] = useState(false)
  const refresh = useRefresh()
  const estimate = useEstimate(id, load, test, asked)
  const begin = useMutation({
    mutationFn: start,
    onSuccess: ({ files }) => {
      toast.success(`${files} ${files === 1 ? 'file waits' : 'files wait'} to be converted. Activity shows how far it is.`)
      setAsked(false)
      refresh()
    },
    onError: (error) => toast.error(error.message),
  })
  if (!asked) {
    return (
      <Button type="button" variant="outline" size="sm" aria-label={`${label}: ${name}`} onClick={() => setAsked(true)}>
        {label}
      </Button>
    )
  }
  const numbers = estimate.data?.estimate
  // Hours and space are shown before anything can start.
  const ready = numbers !== undefined && (numbers.make === 0 || known(numbers))
  const any = numbers ? numbers.files - numbers.native > 0 : false
  return (
    <div className="grid basis-full gap-2 rounded-lg bg-muted/40 p-3 text-sm">
      {estimate.isPending && <p className="text-muted-foreground">Counting the files…</p>}
      {estimate.isError && <p className="text-destructive">Could not count the files: {estimate.error.message}</p>}
      {numbers && estimateWords(numbers).map((line) => <p key={line}>{line}</p>)}
      {numbers && (numbers.make > 0 || numbers.sampleOnly > 0) && (
        <p className="flex items-center gap-2 text-xs text-muted-foreground">
          {numbers.testing && !numbers.waitsFor && <Loader2Icon className="size-3 shrink-0 animate-spin" aria-hidden />}
          {sourceWords(numbers)}
        </p>
      )}
      {any && !goOn && (
        <p className="text-xs text-muted-foreground">After the first five it stops, so that you can look at them. New files go first.</p>
      )}
      <div className="flex flex-wrap gap-2">
        {any && (
          <Button type="button" size="sm" disabled={begin.isPending || !ready} onClick={() => begin.mutate()}>
            {begin.isPending && <Loader2Icon className="animate-spin" />} Start
          </Button>
        )}
        <Button type="button" size="sm" variant="ghost" onClick={() => setAsked(false)}>
          {any ? 'Cancel' : 'Close'}
        </Button>
      </div>
    </div>
  )
}

/** Convert what is there already. */
function ConvertExisting({ of, profile }: { of: VersionOwner; profile: ConversionProfile }) {
  return (
    <AskFirst
      label="Convert existing files"
      name={profile.name}
      goOn={profile.goOn}
      id={[of.kind, of.id, profile.id]}
      load={() => versionsApi.estimate(of, profile.id)}
      test={() => versionsApi.test(of, profile.id)}
      start={() => versionsApi.convertExisting(of, profile.id)}
    />
  )
}

/** The versions a profile made before it was changed: they stay, unless somebody wants them anew. */
export function OlderVersions({ profile }: { profile: ConversionProfile }) {
  if (profile.older === 0) return null
  return (
    <div className="mb-2 flex flex-wrap items-center justify-between gap-x-4 gap-y-2 rounded-lg border border-border/60 p-3 text-sm">
      <p className="min-w-0 flex-1 basis-64">
        {profile.older === 1 ? '1 version was' : `${profile.older} versions were`} made before this profile was changed, and {profile.older === 1 ? 'stays' : 'stay'} as{' '}
        {profile.older === 1 ? 'it is' : 'they are'}.
      </p>
      <AskFirst
        label="Make them again"
        name={profile.name}
        goOn={profile.goOn}
        id={['older', profile.id, JSON.stringify(profile.settings)]}
        load={() => versionsApi.estimateOf(profile.id, 'older')}
        test={() => versionsApi.testOf(profile.id, 'older')}
        start={() => versionsApi.makeAgain(profile.id)}
      />
    </div>
  )
}

/** After the first five: what the others take, reckoned from those. */
function LookAt({ profile, onGoOn, onCancel, busy }: { profile: VersionActivity['toLookAt'][number]; onGoOn: () => void; onCancel: () => void; busy: boolean }) {
  const rest = useQuery({
    queryKey: ['versions', 'estimate', 'waiting', profile.profileId, profile.waiting],
    queryFn: () => versionsApi.estimateOf(profile.profileId, 'waiting'),
    staleTime: 60_000,
  }).data?.estimate
  return (
    <div className="flex flex-wrap items-center justify-between gap-3 rounded-lg bg-muted/40 p-3 text-sm">
      <div className="min-w-0 flex-1 basis-64">
        <p>
          The first five of “{profile.name}” are ready. Play one or two and see whether you like them. {profile.waiting} more{' '}
          {profile.waiting === 1 ? 'is' : 'are'} made when you press Go on.
        </p>
        {rest && rest.make > 0 && (
          <p className="mt-1 text-xs text-muted-foreground">
            They take {rangeWords(rest)}. {sourceWords(rest)}
          </p>
        )}
      </div>
      <div className="flex gap-2">
        <Button size="sm" disabled={busy} onClick={onGoOn}>
          Go on
        </Button>
        <Button size="sm" variant="ghost" disabled={busy} onClick={onCancel}>
          Do not make them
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

function Row({ row, withTitle, waits }: { row: VersionRow; withTitle: boolean; waits: boolean }) {
  const refresh = useRefresh()
  const [sure, setSure] = useState(false)
  const act = { onSuccess: refresh, onError: (error: Error) => toast.error(error.message) }
  const retry = useMutation({ mutationFn: () => versionsApi.retry(row.id), ...act })
  const remove = useMutation({ mutationFn: () => versionsApi.remove(row.id), ...act })
  const failed = row.playFailed || row.failedOn.length > 0
  const again = failed || row.state === 'failed' || row.state === 'left'
  // Of a list of what waits: one that is made again is ready as well.
  const state = waits ? 'waiting' : row.state
  const episode = row.seasonNumber != null && row.episodeNumber != null ? `S${row.seasonNumber} E${row.episodeNumber} · ` : ''
  return (
    <li className="flex flex-wrap items-center gap-x-3 gap-y-2 py-3 text-sm">
      <Badge variant="secondary" className={STATE[state].style}>
        {STATE[state].label}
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
        {row.again && !waits && <p className="text-xs text-muted-foreground">It is made again, and stays in use until then.</p>}
        {row.failedOn.length > 0 && (
          <p className="text-xs text-destructive">
            {row.failedOn.join(', ')} could not play it. {row.playFailed ? 'Every device gets the original instead.' : 'Others still get it.'}
          </p>
        )}
      </div>
      {again && !waits && (
        <Button variant="ghost" size="sm" disabled={retry.isPending} onClick={() => retry.mutate()}>
          <RotateCcwIcon /> {failed ? 'Use it again' : 'Try again'}
        </Button>
      )}
      {state === 'ready' &&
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

function Rows({ rows, withTitle = false, waits = false }: { rows: VersionRow[]; withTitle?: boolean; waits?: boolean }) {
  const [all, setAll] = useState(false)
  const shown = all ? rows : rows.slice(0, 5)
  return (
    <>
      <ul className="divide-y divide-border/60">
        {shown.map((row) => (
          <Row key={row.id} row={row} withTitle={withTitle} waits={waits} />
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
          <LookAt
            key={profile.profileId}
            profile={profile}
            busy={goOn.isPending || cancel.isPending}
            onGoOn={() => goOn.mutate(profile.profileId)}
            onCancel={() => cancel.mutate(profile.profileId)}
          />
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
            {list && <Rows key={list} rows={data[list]} withTitle waits={list === 'waiting'} />}
          </div>
        )}
      </CardContent>
    </Card>
  )
}
