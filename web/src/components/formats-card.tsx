import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { ChevronDownIcon, FlaskConicalIcon, Loader2Icon, PlusIcon, Trash2Icon, XIcon } from 'lucide-react'
import { useState, type FormEvent } from 'react'
import { toast } from 'sonner'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { api, type ConditionKind, type CustomFormat, type FormatCondition, type NameExplanation } from '@/lib/api'
import { selectClass } from '@/lib/styles'

const KIND_LABEL: Record<ConditionKind, string> = {
  release_title: 'Release name matches',
  release_group: 'Release group matches',
  source: 'Source is',
  resolution: 'Resolution is',
  size: 'Size is between',
}

const NEW_CONDITION: FormatCondition = { kind: 'release_title', value: '', minGb: null, maxGb: null, negate: false, required: false }

function ConditionRow({ condition, onChange, onRemove }: { condition: FormatCondition; onChange: (c: FormatCondition) => void; onRemove: () => void }) {
  const set = (change: Partial<FormatCondition>) => onChange({ ...condition, ...change })
  return (
    <div className="flex flex-wrap items-center gap-2">
      <select
        aria-label="Kind of condition"
        className={`${selectClass} w-52`}
        value={condition.kind}
        onChange={(e) => set({ kind: e.target.value as ConditionKind, value: '', minGb: null, maxGb: null })}
      >
        {(Object.keys(KIND_LABEL) as ConditionKind[]).map((kind) => (
          <option key={kind} value={kind}>
            {KIND_LABEL[kind]}
          </option>
        ))}
      </select>
      {(condition.kind === 'release_title' || condition.kind === 'release_group') && (
        <Input
          aria-label="Pattern"
          className="min-w-40 flex-1 font-mono text-xs"
          placeholder="\bx265\b|hevc"
          value={condition.value}
          onChange={(e) => set({ value: e.target.value })}
        />
      )}
      {condition.kind === 'source' && (
        <select aria-label="Source" className={`${selectClass} w-36`} value={condition.value} onChange={(e) => set({ value: e.target.value })}>
          <option value="">Choose…</option>
          {['remux', 'bluray', 'web', 'hdtv', 'dvd', 'cam'].map((v) => (
            <option key={v} value={v}>
              {v}
            </option>
          ))}
        </select>
      )}
      {condition.kind === 'resolution' && (
        <select aria-label="Resolution" className={`${selectClass} w-36`} value={condition.value} onChange={(e) => set({ value: e.target.value })}>
          <option value="">Choose…</option>
          {['2160', '1080', '720', '480'].map((v) => (
            <option key={v} value={v}>
              {v}p
            </option>
          ))}
        </select>
      )}
      {condition.kind === 'size' && (
        <>
          <Input
            aria-label="Smallest size in GB"
            type="number"
            min={0}
            step="0.1"
            placeholder="0"
            className="w-24"
            value={condition.minGb ?? ''}
            onChange={(e) => set({ minGb: e.target.value === '' ? null : Number(e.target.value) })}
          />
          <span className="text-sm text-muted-foreground">and</span>
          <Input
            aria-label="Largest size in GB"
            type="number"
            min={0}
            step="0.1"
            placeholder="any"
            className="w-24"
            value={condition.maxGb ?? ''}
            onChange={(e) => set({ maxGb: e.target.value === '' ? null : Number(e.target.value) })}
          />
          <span className="text-sm text-muted-foreground">GB</span>
        </>
      )}
      <label className="flex items-center gap-1.5 text-xs">
        <input type="checkbox" className="size-4 accent-[var(--primary)]" checked={condition.required} onChange={(e) => set({ required: e.target.checked })} />
        Must hold
      </label>
      <label className="flex items-center gap-1.5 text-xs">
        <input type="checkbox" className="size-4 accent-[var(--primary)]" checked={condition.negate} onChange={(e) => set({ negate: e.target.checked })} />
        Not
      </label>
      <Button type="button" variant="ghost" size="icon-sm" aria-label="Remove this condition" onClick={onRemove}>
        <XIcon />
      </Button>
    </div>
  )
}

function FormatForm({ format, onDone }: { format?: CustomFormat; onDone: () => void }) {
  const queryClient = useQueryClient()
  const [name, setName] = useState(format?.name ?? '')
  const [conditions, setConditions] = useState<FormatCondition[]>(format?.conditions ?? [NEW_CONDITION])
  const done = (message: string) => {
    toast.success(message)
    void queryClient.invalidateQueries({ queryKey: ['custom-formats'] })
    onDone()
  }
  const save = useMutation({
    mutationFn: () => (format ? api.updateCustomFormat(format.id, { name, conditions }) : api.createCustomFormat({ name, conditions })),
    onSuccess: () => done('Saved'),
    onError: (error) => toast.error(error.message),
  })
  const remove = useMutation({
    mutationFn: () => api.deleteCustomFormat(format!.id),
    onSuccess: () => done(`Removed ${format!.name}`),
    onError: (error) => toast.error(error.message),
  })
  function submit(event: FormEvent) {
    event.preventDefault()
    save.mutate()
  }
  return (
    <form onSubmit={submit} className="grid min-w-0 gap-4 rounded-xl border border-border/60 bg-background/40 p-4">
      <div className="grid max-w-sm gap-1.5">
        <Label htmlFor={`format-name-${format?.id ?? 'new'}`}>Name</Label>
        <Input id={`format-name-${format?.id ?? 'new'}`} required maxLength={64} placeholder="x265" value={name} onChange={(e) => setName(e.target.value)} />
      </div>
      <div className="grid gap-2">
        {conditions.map((condition, index) => (
          <ConditionRow
            key={index}
            condition={condition}
            onChange={(next) => setConditions(conditions.map((c, i) => (i === index ? next : c)))}
            onRemove={() => setConditions(conditions.filter((_, i) => i !== index))}
          />
        ))}
        <div>
          <Button type="button" variant="outline" size="sm" onClick={() => setConditions([...conditions, NEW_CONDITION])}>
            <PlusIcon /> Add a condition
          </Button>
        </div>
        <p className="text-xs text-muted-foreground">
          A release matches when every “Must hold” condition holds and, if there are others, at least one of them does. Patterns are regular expressions and
          ignore case.
        </p>
      </div>
      <div className="flex flex-wrap gap-2">
        <Button type="submit" disabled={save.isPending}>
          {save.isPending && <Loader2Icon className="animate-spin" />} Save
        </Button>
        <Button type="button" variant="ghost" onClick={onDone}>
          Cancel
        </Button>
        {format && (
          <Button type="button" variant="ghost" className="ml-auto text-destructive" disabled={remove.isPending} onClick={() => remove.mutate()}>
            <Trash2Icon /> Remove
          </Button>
        )}
      </div>
    </form>
  )
}

export function FormatsCard() {
  const formats = useQuery({ queryKey: ['custom-formats'], queryFn: api.customFormats })
  const [open, setOpen] = useState<number | 'new' | null>(null)
  return (
    <Card className="bg-card/60 backdrop-blur">
      <CardHeader>
        <CardTitle>Custom formats</CardTitle>
        <CardDescription>
          Named conditions on a release, such as a codec, a group or a size range. Give each a score in a quality profile to prefer or avoid it.
        </CardDescription>
      </CardHeader>
      <CardContent className="grid min-w-0 grid-cols-1 gap-3">
        {formats.isError && <p className="text-sm text-destructive">Could not load custom formats: {formats.error.message}</p>}
        {(formats.data?.customFormats ?? []).map((format) => (
          <div key={format.id} className="min-w-0">
            <button
              type="button"
              aria-expanded={open === format.id}
              onClick={() => setOpen(open === format.id ? null : format.id)}
              className="flex w-full items-center gap-3 rounded-lg py-2 text-left outline-none focus-visible:ring-2 focus-visible:ring-ring"
            >
              <ChevronDownIcon className={`size-4 shrink-0 text-muted-foreground transition-transform ${open === format.id ? '' : '-rotate-90'}`} aria-hidden />
              <span className="font-medium">{format.name}</span>
              <span className="text-xs text-muted-foreground">
                {format.conditions.length} {format.conditions.length === 1 ? 'condition' : 'conditions'}
              </span>
            </button>
            {open === format.id && <FormatForm format={format} onDone={() => setOpen(null)} />}
          </div>
        ))}
        {open === 'new' ? (
          <FormatForm onDone={() => setOpen(null)} />
        ) : (
          <div>
            <Button variant="outline" onClick={() => setOpen('new')}>
              <PlusIcon /> Add a custom format
            </Button>
          </div>
        )}
      </CardContent>
    </Card>
  )
}

/** Type a release name and see what AlphaReign reads from it. */
export function NameTesterCard() {
  const [name, setName] = useState('')
  const [result, setResult] = useState<NameExplanation | null>(null)
  const explain = useMutation({
    mutationFn: () => api.explainName(name, null),
    onSuccess: setResult,
    onError: (error) => toast.error(error.message),
  })
  function submit(event: FormEvent) {
    event.preventDefault()
    explain.mutate()
  }
  const episode = result?.episode
  const movie = result?.movie
  return (
    <Card className="bg-card/60 backdrop-blur">
      <CardHeader>
        <CardTitle>Try a release name</CardTitle>
        <CardDescription>See the quality, title and custom formats AlphaReign reads from a name.</CardDescription>
      </CardHeader>
      <CardContent className="grid gap-4">
        <form onSubmit={submit} className="flex flex-wrap gap-2">
          <Input
            aria-label="Release name"
            required
            className="min-w-60 flex-1 font-mono text-xs"
            placeholder="Movie.Title.2024.1080p.WEB-DL.x265-GROUP"
            value={name}
            onChange={(e) => {
              setName(e.target.value)
              setResult(null)
            }}
          />
          <Button type="submit" variant="outline" disabled={explain.isPending}>
            {explain.isPending ? <Loader2Icon className="animate-spin" /> : <FlaskConicalIcon />} Read it
          </Button>
        </form>
        {result && (
          <dl className="grid gap-x-6 gap-y-2 text-sm sm:grid-cols-[10rem_1fr]">
            <dt className="text-muted-foreground">Quality</dt>
            <dd>
              <Badge variant="outline">{result.quality}</Badge>
            </dd>
            {episode ? (
              <>
                <dt className="text-muted-foreground">Series</dt>
                <dd>{episode.release.title || 'No title in the name'}</dd>
                <dt className="text-muted-foreground">Season and episode</dt>
                <dd>
                  Season {episode.season}
                  {episode.fullSeason ? ', the whole season' : `, episode ${episode.episodes.join(', ')}`}
                </dd>
                <dt className="text-muted-foreground">Release group</dt>
                <dd>{episode.release.releaseGroup ?? 'None found'}</dd>
              </>
            ) : movie ? (
              <>
                <dt className="text-muted-foreground">Movie</dt>
                <dd>
                  {movie.title}
                  {movie.year ? ` (${movie.year})` : ''}
                </dd>
                <dt className="text-muted-foreground">Release group</dt>
                <dd>{movie.releaseGroup ?? 'None found'}</dd>
              </>
            ) : (
              <>
                <dt className="text-muted-foreground">Title</dt>
                <dd>AlphaReign could not find where the title ends.</dd>
              </>
            )}
            <dt className="text-muted-foreground">Custom formats</dt>
            <dd className="flex flex-wrap gap-1.5">{result.formats.length === 0 ? 'None match' : result.formats.map((f) => <Badge key={f}>{f}</Badge>)}</dd>
          </dl>
        )}
      </CardContent>
    </Card>
  )
}
