import { useInfiniteQuery, useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { DownloadIcon, Loader2Icon, SearchIcon, SquareIcon } from 'lucide-react'
import { useEffect, useState } from 'react'
import { Link } from 'react-router-dom'
import { toast } from 'sonner'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { Skeleton } from '@/components/ui/skeleton'
import { api, type TakeoverLineFilter, type TakeoverPart, type TakeoverRun } from '@/lib/api'
import { formatBytes } from '@/lib/format'
import { PARTS, byShown, isGoing, runText, tally, tallyText, upperFirst, wasBegun } from '@/lib/takeover'
import { followTakeover } from '@/lib/takeover-follow'

const KIND_NAME: Record<string, string> = { sonarr: 'Sonarr', radarr: 'Radarr', plex: 'Plex', jellyfin: 'Jellyfin' }

const when = (seconds: number) => new Date(seconds * 1000).toLocaleString(undefined, { dateStyle: 'medium', timeStyle: 'short' })

/** The single lines of one part, a hundred at a time, under the library or the person they belong to. */
function Lines({ run, filter }: { run: TakeoverRun; filter: TakeoverLineFilter }) {
  const lines = useInfiniteQuery({
    queryKey: ['takeover-lines', run.id, run.state, filter],
    queryFn: ({ pageParam }) => api.takeoverLines(run.id, { ...filter, after: pageParam }),
    initialPageParam: 0,
    getNextPageParam: (last) => last.next ?? undefined,
  })
  if (lines.isPending) return <Skeleton className="mt-2 h-16 w-full" />
  if (lines.isError) return <p className="mt-2 text-sm text-destructive">{lines.error.message}</p>
  const all = lines.data.pages.flatMap((page) => page.lines)
  return (
    <div className="mt-2 max-h-96 overflow-y-auto rounded-lg border border-border/60 px-3 py-1 text-xs">
      <ul>
        {all.map((line, index) => (
          <li key={line.id} className="py-1.5">
            {line.shown && line.shown !== all[index - 1]?.shown && <p className="pt-1 pb-1.5 font-medium text-muted-foreground">{line.shown}</p>}
            <div className="flex items-start gap-3">
              <span className="min-w-0 flex-1 break-words">{line.label}</span>
              {line.size !== null && <span className="shrink-0 text-muted-foreground">{formatBytes(line.size)}</span>}
            </div>
            {(line.note ?? line.why) && <p className="break-words text-muted-foreground">{upperFirst(line.note ?? line.why ?? '')}</p>}
          </li>
        ))}
      </ul>
      {lines.hasNextPage && (
        <Button variant="ghost" size="sm" className="my-1" disabled={lines.isFetchingNextPage} onClick={() => void lines.fetchNextPage()}>
          {lines.isFetchingNextPage && <Loader2Icon className="animate-spin" />} Show more
        </Button>
      )}
    </div>
  )
}

/** Libraries, titles, files or watch marks: the numbers, and the lines behind each of them. */
function PartReport({ run, part, name }: { run: TakeoverRun; part: TakeoverPart; name: string }) {
  const [open, setOpen] = useState<'take' | 'skip' | 'here' | 'failed' | null>(null)
  const counts = (run.counts ?? []).filter((count) => count.part === part)
  if (counts.length === 0) return null
  const begun = wasBegun(run)
  const sum = tally(counts)
  const groups = byShown(counts).filter(({ shown }) => shown !== '')
  const choices = [
    { key: 'failed', number: sum.failed, text: 'Could not be taken' },
    { key: 'skip', number: sum.skipped, text: 'Left out, and why' },
    { key: 'take', number: sum.open + sum.done + sum.failed, text: begun ? 'The whole list' : 'What comes in' },
    { key: 'here', number: sum.here, text: 'Here already' },
  ] as const
  return (
    <section aria-label={name} className="py-4">
      <div className="flex flex-wrap items-baseline justify-between gap-x-3">
        <h4 className="text-sm font-medium">{name}</h4>
        {sum.bytes > 0 && <span className="text-xs text-muted-foreground">{formatBytes(sum.bytes)}</span>}
      </div>
      <p className="text-sm text-muted-foreground">{tallyText(sum, begun)}</p>
      {(part === 'file' || part === 'mark') && groups.length > 1 && (
        <ul className="mt-2 grid gap-1 text-xs text-muted-foreground">
          {groups.map(({ shown, sum: some }) => (
            <li key={shown} className="flex flex-wrap gap-x-3">
              <span className="min-w-0 basis-32 font-medium break-words text-foreground">{shown}</span>
              <span className="min-w-0 flex-1 basis-40">
                {tallyText(some, begun)}
                {some.bytes > 0 && ` · ${formatBytes(some.bytes)}`}
              </span>
            </li>
          ))}
        </ul>
      )}
      <div className="mt-2 flex flex-wrap gap-2">
        {choices
          .filter(({ number }) => number > 0)
          .map(({ key, text }) => (
            <Button
              key={key}
              variant={open === key ? 'secondary' : 'outline'}
              size="sm"
              aria-expanded={open === key}
              onClick={() => setOpen(open === key ? null : key)}
            >
              {text}
            </Button>
          ))}
      </div>
      {open && <Lines run={run} filter={open === 'failed' ? { part, failed: true } : { part, plan: open }} />}
    </section>
  )
}

/** Moving over from Plex, Jellyfin, Sonarr and Radarr: a preview, the import, and what came of it (docs/takeover.md). */
export function TakeoverCard() {
  const queryClient = useQueryClient()
  const [off, setOff] = useState<string[]>([])
  const [shownRun, setShownRun] = useState<number | null>(null)
  const page = useQuery({
    queryKey: ['takeover'],
    queryFn: api.takeover,
    refetchInterval: (query) => (isGoing(query.state.data?.run) ? 2000 : false),
  })
  const earlier = useQuery({
    queryKey: ['takeover', shownRun],
    queryFn: () => api.takeoverRun(shownRun!),
    enabled: shownRun !== null,
  })
  // The cards below show what this one, and each of the others, brings about.
  useEffect(() => followTakeover(queryClient), [queryClient])
  const newest = page.data?.run ?? null
  const state = newest?.state
  // When an import ends, the library and its titles are others than before.
  useEffect(() => {
    if (state === 'done' || state === 'stopped') {
      void queryClient.invalidateQueries({ queryKey: ['libraries'] })
      void queryClient.invalidateQueries({ queryKey: ['titles'] })
    }
  }, [state, queryClient])
  const options = {
    onSuccess: () => {
      setShownRun(null)
      void queryClient.invalidateQueries({ queryKey: ['takeover'] })
    },
    onError: (error: Error) => toast.error(error.message),
  }
  const apps = page.data?.apps ?? []
  const servers = page.data?.servers ?? []
  const chosen = {
    apps: apps.filter((app) => !off.includes(`app${app.id}`)).map((app) => app.id),
    servers: servers.filter((server) => !off.includes(`server${server.id}`)).map((server) => server.id),
  }
  const preview = useMutation({ mutationFn: () => api.previewTakeover(chosen), ...options })
  const begin = useMutation({ mutationFn: (id: number) => api.startTakeover(id), ...options })
  const stop = useMutation({ mutationFn: (id: number) => api.stopTakeover(id), ...options })
  const going = isGoing(newest)
  const run = shownRun === null || shownRun === newest?.id ? newest : (earlier.data?.run ?? null)
  const isNewest = run !== null && run.id === newest?.id
  const sum = tally(run?.counts ?? [])
  const canStart = isNewest && sum.open > 0 && (run.state === 'previewed' || (run.state === 'stopped' && run.previewedAt !== null))
  const sources = [
    ...apps.map((app) => ({ key: `app${app.id}`, name: app.name, kind: app.kind, text: 'Titles and files' })),
    ...servers.map((server) => ({
      key: `server${server.id}`,
      name: server.name,
      kind: server.kind,
      text: server.people.length > 0 ? `Files, and the watch marks of ${server.people.join(', ')}` : 'Files. Nobody is linked to it, so no watch marks',
    })),
  ]
  return (
    <Card>
      <CardHeader>
        <CardTitle>Move over from Plex, Jellyfin, Sonarr and Radarr</CardTitle>
        <CardDescription>
          Brings in the files where they are, with their names and dates, and what each person has watched. Nothing is written to the other apps. What comes in
          is left alone: AlphaReign does not change, replace, rename or delete it, and downloads nothing for it. The other apps go on as before.
        </CardDescription>
      </CardHeader>
      <CardContent className="grid gap-4">
        {page.isPending && <Skeleton className="h-24 w-full" />}
        {page.isError && <p className="text-sm text-destructive">Could not load the import: {page.error.message}</p>}
        {page.data && (
          <>
            {sources.length > 0 ? (
              <fieldset className="grid gap-2" disabled={going}>
                <legend className="mb-2 text-sm font-medium">Read from</legend>
                {sources.map((source) => (
                  <label key={source.key} className="flex items-start gap-3 rounded-lg border border-border/60 px-3 py-2 text-sm">
                    <input
                      type="checkbox"
                      className="mt-0.5 size-4 accent-primary"
                      checked={!off.includes(source.key)}
                      onChange={(e) => setOff(e.target.checked ? off.filter((key) => key !== source.key) : [...off, source.key])}
                    />
                    <span className="min-w-0">
                      <span className="font-medium break-words">{source.name}</span>{' '}
                      {source.name !== KIND_NAME[source.kind] && <span className="text-muted-foreground">({KIND_NAME[source.kind]})</span>}
                      <span className="block text-xs break-words text-muted-foreground">{source.text}</span>
                    </span>
                  </label>
                ))}
              </fieldset>
            ) : (
              <p className="text-sm text-muted-foreground">No app is connected yet.</p>
            )}
            <p className="text-xs text-muted-foreground">
              Add Sonarr and Radarr in the card below, and Plex or Jellyfin with its people under{' '}
              <Link to="/settings?tab=connections" className="underline underline-offset-2">
                Connections
              </Link>
              . The files must be in the media folder, <span className="font-mono break-all">{page.data.mediaFolder}</span>. When the old apps use a folder
              beside it, mount the folder above both as the media folder: AlphaReign finds its libraries there at the next start.
            </p>
            <Button
              variant={canStart ? 'outline' : 'default'}
              className="w-fit"
              disabled={going || preview.isPending || chosen.apps.length + chosen.servers.length === 0}
              onClick={() => preview.mutate()}
            >
              {preview.isPending || newest?.state === 'previewing' ? <Loader2Icon className="animate-spin" /> : <SearchIcon />}
              {newest ? 'Make a new preview' : 'Make a preview'}
            </Button>
          </>
        )}
        {newest && (
          <section aria-labelledby="takeover-run" className="border-t border-border/60 pt-4">
            <div className="flex flex-wrap items-center justify-between gap-3">
              <h3 id="takeover-run" className="text-sm font-medium">
                {run && wasBegun(run) ? 'Import' : 'Preview'}
              </h3>
              {(page.data?.runs.length ?? 0) > 1 && (
                <select
                  aria-label="Which one to show"
                  className="h-9 min-w-0 rounded-md border border-input bg-background px-3 text-sm"
                  value={shownRun ?? newest.id}
                  onChange={(e) => setShownRun(Number(e.target.value))}
                >
                  {page.data?.runs.map((one) => (
                    <option key={one.id} value={one.id}>
                      {when(one.createdAt)}, {wasBegun(one) ? 'import' : 'preview'}
                    </option>
                  ))}
                </select>
              )}
            </div>
            {!run && earlier.isPending && <Skeleton className="mt-2 h-16 w-full" />}
            {earlier.isError && <p className="mt-2 text-sm text-destructive">{earlier.error.message}</p>}
            {run && (
              <>
                <p role="status" className="mt-1 text-sm text-muted-foreground">
                  {runText(run)}
                </p>
                {run.step && (
                  <p className="mt-2 flex items-start gap-2 text-sm">
                    <Loader2Icon className="mt-0.5 size-4 shrink-0 animate-spin" /> <span className="min-w-0 break-words">{run.step}</span>
                  </p>
                )}
                {run.error && <p className="mt-2 text-sm break-words text-destructive">{run.error}</p>}
                <div className="mt-3 flex flex-wrap gap-2 empty:hidden">
                  {canStart && (
                    <Button disabled={begin.isPending} onClick={() => begin.mutate(run.id)}>
                      {begin.isPending ? <Loader2Icon className="animate-spin" /> : <DownloadIcon />} {run.state === 'stopped' ? 'Go on' : 'Import'}
                    </Button>
                  )}
                  {isNewest && going && (
                    <Button variant="outline" disabled={stop.isPending} onClick={() => stop.mutate(run.id)}>
                      <SquareIcon /> Stop
                    </Button>
                  )}
                </div>
                <div className="divide-y divide-border/60">
                  {PARTS.map(({ part, name }) => (
                    <PartReport key={`${run.id}-${part}`} run={run} part={part} name={name} />
                  ))}
                </div>
              </>
            )}
          </section>
        )}
      </CardContent>
    </Card>
  )
}
