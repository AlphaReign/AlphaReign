import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { DownloadIcon, Loader2Icon, PlusIcon, Trash2Icon } from 'lucide-react'
import { useId, useState, type FormEvent } from 'react'
import { toast } from 'sonner'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { api, type ImportMode, type ImportRun, type ImportSource, type ImportSourceKind } from '@/lib/api'
import { selectClass } from '@/lib/styles'

const KIND_NAME: Record<ImportSourceKind, string> = { sonarr: 'Sonarr', radarr: 'Radarr', shoko: 'Shoko' }
const KIND_HELP: Record<ImportSourceKind, string> = {
  sonarr: 'The API key is under Settings, General in Sonarr.',
  radarr: 'The API key is under Settings, General in Radarr.',
  shoko: 'Make an API key in Shoko under Settings, API keys.',
}

const busy = (run?: ImportRun) => run?.state === 'queued' || run?.state === 'running'

/** Asks for the last runs every two seconds while one of them is still going. */
function useRuns() {
  return useQuery({
    queryKey: ['import-runs'],
    queryFn: api.importRuns,
    refetchInterval: (query) => {
      const data = query.state.data
      const all = Object.values(data?.apps ?? {})
      return all.some(busy) ? 2000 : false
    },
  })
}

function RunReport({ run }: { run?: ImportRun }) {
  const [open, setOpen] = useState(false)
  if (!run) return <p className="text-xs text-muted-foreground">Not imported yet.</p>
  if (busy(run)) {
    return (
      <p role="status" className="flex items-center gap-2 text-xs text-muted-foreground">
        <Loader2Icon className="size-3.5 animate-spin" /> Importing…
      </p>
    )
  }
  if (run.state === 'failed' || !run.report) {
    return <p className="text-xs text-destructive">The import failed: {run.error ?? 'no report'}</p>
  }
  const r = run.report
  const when = run.finishedAt ? new Date(run.finishedAt * 1000).toLocaleString() : ''
  return (
    <div className="grid gap-1 text-xs text-muted-foreground">
      <p>
        {when && `${when}: `}
        {r.titles} titles, {r.added} new, {r.known} already here
        {r.requested > 0 && `, ${r.requested} requested`}
        {r.watched > 0 && `, ${r.watched} marked as watched`}.{' '}
        {r.files > 0 && `Files in the library folders: ${r.filesAdded} taken, ${r.filesKnown} already here`}
        {r.skippedCount > 0 && ` ${r.skippedCount} not taken.`}
      </p>
      {r.warning && <p className="text-amber-600 dark:text-amber-400">{r.warning}</p>}
      {r.skippedCount > 0 && (
        <>
          <button type="button" className="w-fit underline" onClick={() => setOpen(!open)}>
            {open ? 'Hide' : 'Show'} what was not taken
          </button>
          {open && (
            <ul className="max-h-64 overflow-auto rounded-lg border border-border/60 p-2">
              {r.skipped.map(([what, why], index) => (
                <li key={index} className="py-0.5">
                  <span className="font-medium text-foreground">{what}</span>: {why}
                </li>
              ))}
              {r.skippedCount > r.skipped.length && <li className="py-0.5">…and {r.skippedCount - r.skipped.length} more.</li>}
            </ul>
          )}
        </>
      )}
    </div>
  )
}

function AddSource({ onDone }: { onDone: () => void }) {
  const queryClient = useQueryClient()
  const id = useId()
  const [kind, setKind] = useState<ImportSourceKind>('sonarr')
  const [name, setName] = useState('')
  const [url, setUrl] = useState('')
  const [apiKey, setApiKey] = useState('')
  const add = useMutation({
    mutationFn: () => api.createImportSource({ kind, name, url, apiKey }),
    onSuccess: ({ source, version }) => {
      toast.success(`Added ${source.name} (${version}).`)
      void queryClient.invalidateQueries({ queryKey: ['import-sources'] })
      onDone()
    },
    onError: (e) => toast.error(e.message),
  })
  const submit = (event: FormEvent) => {
    event.preventDefault()
    add.mutate()
  }
  return (
    <form onSubmit={submit} className="grid gap-3 rounded-lg border border-border/60 p-3 sm:grid-cols-2">
      <div className="grid gap-1.5">
        <Label htmlFor={`${id}-kind`}>App</Label>
        <select id={`${id}-kind`} className={selectClass} value={kind} onChange={(e) => setKind(e.target.value as ImportSourceKind)}>
          {Object.entries(KIND_NAME).map(([value, label]) => (
            <option key={value} value={value}>
              {label}
            </option>
          ))}
        </select>
      </div>
      <div className="grid gap-1.5">
        <Label htmlFor={`${id}-name`}>Name</Label>
        <Input id={`${id}-name`} placeholder={KIND_NAME[kind]} value={name} onChange={(e) => setName(e.target.value)} />
      </div>
      <div className="grid gap-1.5">
        <Label htmlFor={`${id}-url`}>Address</Label>
        <Input id={`${id}-url`} required placeholder="http://192.168.1.10:8989" value={url} onChange={(e) => setUrl(e.target.value)} />
      </div>
      <div className="grid gap-1.5">
        <Label htmlFor={`${id}-key`}>API key</Label>
        <Input id={`${id}-key`} required type="password" autoComplete="off" value={apiKey} onChange={(e) => setApiKey(e.target.value)} />
      </div>
      <p className="text-xs text-muted-foreground sm:col-span-2">{KIND_HELP[kind]} AlphaReign only reads from it.</p>
      <div className="flex gap-2 sm:col-span-2">
        <Button type="submit" disabled={add.isPending}>
          {add.isPending ? <Loader2Icon className="animate-spin" /> : <PlusIcon />} Check and add
        </Button>
        <Button type="button" variant="ghost" onClick={onDone}>
          Cancel
        </Button>
      </div>
    </form>
  )
}

/** One saved app, with the choice of how its titles come in. */
function SourceRow({
  source,
  last,
  starting,
  onRun,
  onRemove,
}: {
  source: ImportSource
  last?: ImportRun
  starting: boolean
  onRun: (mode: ImportMode) => void
  onRemove: () => void
}) {
  const id = useId()
  const [mode, setMode] = useState<ImportMode>('added')
  return (
    <li className="grid gap-2 px-3 py-2">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div className="min-w-0">
          <p className="text-sm font-medium">
            {source.name} <span className="text-muted-foreground">({KIND_NAME[source.kind]})</span>
          </p>
          <p className="truncate text-xs text-muted-foreground">{source.url}</p>
        </div>
        <div className="flex flex-wrap items-center gap-2">
          <label htmlFor={`${id}-mode`} className="sr-only">
            Import as
          </label>
          <select id={`${id}-mode`} className={selectClass} value={mode} onChange={(e) => setMode(e.target.value as ImportMode)}>
            <option value="requested">Import as requested</option>
            <option value="watched">Import as watched</option>
            <option value="added">Add media but don’t request</option>
          </select>
          <Button size="sm" disabled={busy(last) || starting} onClick={() => onRun(mode)}>
            {busy(last) ? <Loader2Icon className="animate-spin" /> : <DownloadIcon />} Import now
          </Button>
          <Button size="sm" variant="ghost" aria-label={`Remove ${source.name}`} onClick={onRemove}>
            <Trash2Icon />
          </Button>
        </div>
      </div>
      <RunReport run={last} />
    </li>
  )
}

/** Titles from Sonarr, Radarr and Shoko: what they keep, and what they look out for as requests. */
export function ImportAppsCard() {
  const queryClient = useQueryClient()
  const sources = useQuery({ queryKey: ['import-sources'], queryFn: api.importSources })
  const runs = useRuns()
  const [adding, setAdding] = useState(false)
  const run = useMutation({
    mutationFn: ({ id, mode }: { id: number; mode: ImportMode }) => api.runImportSource(id, mode),
    onSuccess: () => void queryClient.invalidateQueries({ queryKey: ['import-runs'] }),
    onError: (e) => toast.error(e.message),
  })
  const remove = useMutation({
    mutationFn: api.deleteImportSource,
    onSuccess: () => void queryClient.invalidateQueries({ queryKey: ['import-sources'] }),
    onError: (e) => toast.error(e.message),
  })
  const list = sources.data?.sources ?? []
  return (
    <Card>
      <CardHeader>
        <CardTitle>Titles from Sonarr, Radarr and Shoko</CardTitle>
        <CardDescription>
          Brings in the series and movies they keep: the titles and their ids, not their files. What Shoko keeps goes to an anime library. Choose how the titles
          come in. As requested: what the app looks out for is requested, and AlphaReign fetches what is not on disk; the library folders are looked through
          first, so a file that is there already is not downloaded again. As watched: every title is marked as seen by you, and nothing is fetched. Add media
          but don’t request: the titles are put in the catalogue and nothing more. Nothing in the other app changes, and importing again is safe.
        </CardDescription>
      </CardHeader>
      <CardContent className="grid gap-4">
        {list.length > 0 && (
          <ul className="divide-y divide-border/60 rounded-lg border border-border/60">
            {list.map((source) => (
              <SourceRow
                key={source.id}
                source={source}
                last={runs.data?.apps[String(source.id)]}
                starting={run.isPending}
                onRun={(mode) => run.mutate({ id: source.id, mode })}
                onRemove={() => {
                  if (window.confirm(`Remove ${source.name}? What was imported stays.`)) remove.mutate(source.id)
                }}
              />
            ))}
          </ul>
        )}
        {adding ? (
          <AddSource onDone={() => setAdding(false)} />
        ) : (
          <Button variant="outline" className="w-fit" onClick={() => setAdding(true)}>
            <PlusIcon /> Add Sonarr, Radarr or Shoko
          </Button>
        )}
      </CardContent>
    </Card>
  )
}
