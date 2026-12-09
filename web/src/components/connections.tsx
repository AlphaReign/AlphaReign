import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { CheckCircle2Icon, GaugeIcon, Loader2Icon, KeyRoundIcon, PencilIcon, PlugZapIcon, PlusIcon, Trash2Icon, TriangleAlertIcon } from 'lucide-react'
import { useId, useState, type FormEvent, type ReactNode } from 'react'
import { toast } from 'sonner'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Switch } from '@/components/ui/switch'
import { EditSiteIndexer, SiteIndexerForm } from '@/components/site-indexer-form'
import { useAdvanced } from '@/hooks/use-advanced'
import { selectClass } from '@/lib/styles'
import { USENET_INDEXERS } from '@/lib/usenet-indexers'
import { USENET_PROVIDERS } from '@/lib/usenet-providers'
import { api, type Indexer, type IndexerInput, type UsenetServer, type UsenetServerInput } from '@/lib/api'
import { formatRelative } from '@/lib/format'

function Field({ label, children, className }: { label: string; children: (id: string) => ReactNode; className?: string }) {
  const id = useId()
  return (
    <div className={`grid gap-1.5 ${className ?? ''}`}>
      <Label htmlFor={id}>{label}</Label>
      {children(id)}
    </div>
  )
}

function TestResult({ state }: { state: { ok: boolean; message: string } | null }) {
  if (!state) return null
  return (
    <p
      role="status"
      className={`flex items-start gap-2 rounded-lg border px-3 py-2 text-sm ${
        state.ok ? 'border-emerald-500/30 bg-emerald-500/10' : 'border-destructive/30 bg-destructive/10 text-destructive'
      }`}
    >
      {state.ok ? <CheckCircle2Icon className="mt-0.5 size-4 shrink-0 text-emerald-500" /> : <TriangleAlertIcon className="mt-0.5 size-4 shrink-0" />}
      {state.message}
    </p>
  )
}

// ----- indexers --------------------------------------------------------------

function IndexerForm({ onDone }: { onDone: () => void }) {
  const queryClient = useQueryClient()
  const [form, setForm] = useState<IndexerInput>({
    kind: 'newznab',
    name: '',
    url: '',
    apiKey: '',
    enabled: true,
  })
  const [result, setResult] = useState<{ ok: boolean; message: string } | null>(null)
  const test = useMutation({
    mutationFn: () => api.testIndexer(form),
    onSuccess: () =>
      setResult({
        ok: true,
        message: 'The indexer answered and accepted the key.',
      }),
    onError: (error) => setResult({ ok: false, message: error.message }),
  })
  const create = useMutation({
    mutationFn: () => api.createIndexer(form),
    onSuccess: ({ indexer }) => {
      toast.success(`Added ${indexer.name}`)
      void queryClient.invalidateQueries({ queryKey: ['indexers'] })
      void queryClient.invalidateQueries({ queryKey: ['home'] })
      onDone()
    },
    onError: (error) => setResult({ ok: false, message: error.message }),
  })
  const set = (change: Partial<IndexerInput>) => {
    setForm({ ...form, ...change })
    setResult(null)
  }
  // What the second box holds: a known Usenet indexer, "other", or a kind of torrent source.
  const [choice, setChoice] = useState('')
  const usenet = form.kind === 'newznab'
  /** Fill in what is known about the choice; the person adds the API key. */
  const choose = (value: string) => {
    setChoice(value)
    const known = USENET_INDEXERS.find((indexer) => indexer.name === value)
    if (known) {
      set({ kind: 'newznab', name: known.name, url: known.url })
    } else if (value === 'nyaa') {
      // nyaa.si needs no key.
      set({ kind: 'nyaa', name: 'Nyaa', url: 'https://nyaa.si', apiKey: '' })
    } else if (value === 'torznab') {
      set({ kind: 'torznab', name: '', url: '' })
    } else {
      set({ kind: 'newznab', name: '', url: '' })
    }
  }
  const noKey = form.kind === 'nyaa' || USENET_INDEXERS.some((indexer) => indexer.name === choice && indexer.noKey)
  function submit(event: FormEvent) {
    event.preventDefault()
    create.mutate()
  }
  return (
    <form onSubmit={submit} className="grid gap-4 rounded-xl border border-dashed border-border/70 p-4">
      <div className="grid gap-4 sm:grid-cols-2">
        <Field label="Kind">
          {(id) => (
            <select
              id={id}
              className={`${selectClass} w-full`}
              value={usenet ? 'usenet' : 'torrent'}
              onChange={(e) => {
                setChoice('')
                set({ kind: e.target.value === 'usenet' ? 'newznab' : 'torznab', name: '', url: '', apiKey: '' })
              }}
            >
              <option value="usenet">Usenet</option>
              <option value="torrent">Torrents</option>
            </select>
          )}
        </Field>
        <Field label={usenet ? 'Indexer' : 'Source'}>
          {(id) => (
            <select id={id} required className={`${selectClass} w-full`} value={choice} onChange={(e) => choose(e.target.value)}>
              <option value="" disabled>
                Choose one
              </option>
              {usenet ? (
                <>
                  {USENET_INDEXERS.map((known) => (
                    <option key={known.name} value={known.name}>
                      {known.name}
                    </option>
                  ))}
                  <option value="other">Another Newznab indexer</option>
                </>
              ) : (
                <>
                  <option value="torznab">A Torznab address, for example from Prowlarr or Jackett</option>
                  <option value="nyaa">nyaa.si, searched by AlphaReign itself</option>
                </>
              )}
            </select>
          )}
        </Field>
        <Field label="Name">
          {(id) => <Input id={id} required maxLength={64} placeholder="My indexer" value={form.name} onChange={(e) => set({ name: e.target.value })} />}
        </Field>
        <Field label="Address">
          {(id) => <Input id={id} required type="url" placeholder="https://indexer.example" value={form.url} onChange={(e) => set({ url: e.target.value })} />}
        </Field>
        {!noKey && (
          <Field label="API key" className="sm:col-span-2">
            {(id) => <Input id={id} type="password" autoComplete="off" value={form.apiKey} onChange={(e) => set({ apiKey: e.target.value })} />}
          </Field>
        )}
      </div>
      <TestResult state={result} />
      <div className="flex flex-wrap gap-2">
        <Button type="submit" disabled={create.isPending}>
          {create.isPending && <Loader2Icon className="animate-spin" />} Save
        </Button>
        <Button type="button" variant="outline" disabled={test.isPending || !form.url} onClick={() => test.mutate()}>
          {test.isPending ? <Loader2Icon className="animate-spin" /> : <PlugZapIcon />} Test
        </Button>
        <Button type="button" variant="ghost" onClick={onDone}>
          Cancel
        </Button>
      </div>
    </form>
  )
}

/** Change the name, the address or the API key of a saved indexer. An empty key keeps the saved one. */
function EditIndexer({ indexer, onDone }: { indexer: Indexer; onDone: () => void }) {
  const queryClient = useQueryClient()
  const [form, setForm] = useState({ name: indexer.name, url: indexer.url, apiKey: '' })
  const [result, setResult] = useState<{ ok: boolean; message: string } | null>(null)
  const kind = indexer.kind as IndexerInput['kind']
  const test = useMutation({
    mutationFn: () => api.testIndexer({ ...form, kind, enabled: indexer.enabled, indexerId: indexer.id }),
    onSuccess: () => setResult({ ok: true, message: 'The indexer answered and accepted the key.' }),
    onError: (error) => setResult({ ok: false, message: error.message }),
  })
  const save = useMutation({
    mutationFn: () => api.updateIndexer(indexer.id, { ...form, enabled: indexer.enabled }),
    onSuccess: ({ indexer: saved }) => {
      toast.success(`Saved ${saved.name}`)
      void queryClient.invalidateQueries({ queryKey: ['indexers'] })
      onDone()
    },
    onError: (error) => setResult({ ok: false, message: error.message }),
  })
  const set = (change: Partial<typeof form>) => {
    setForm({ ...form, ...change })
    setResult(null)
  }
  function submit(event: FormEvent) {
    event.preventDefault()
    save.mutate()
  }
  return (
    <form onSubmit={submit} className="grid gap-4 rounded-xl border border-dashed border-border/70 p-4">
      <div className="grid gap-4 sm:grid-cols-2">
        <Field label="Name">{(id) => <Input id={id} required maxLength={64} value={form.name} onChange={(e) => set({ name: e.target.value })} />}</Field>
        <Field label="Address">{(id) => <Input id={id} required type="url" value={form.url} onChange={(e) => set({ url: e.target.value })} />}</Field>
        {indexer.kind !== 'nyaa' && (
          <Field label="API key" className="sm:col-span-2">
            {(id) => (
              <Input
                id={id}
                type="password"
                autoComplete="off"
                placeholder={indexer.hasApiKey ? 'A key is saved. Leave empty to keep it.' : ''}
                value={form.apiKey}
                onChange={(e) => set({ apiKey: e.target.value })}
              />
            )}
          </Field>
        )}
      </div>
      <TestResult state={result} />
      <div className="flex flex-wrap gap-2">
        <Button type="submit" disabled={save.isPending}>
          {save.isPending && <Loader2Icon className="animate-spin" />} Save
        </Button>
        <Button type="button" variant="outline" disabled={test.isPending || !form.url} onClick={() => test.mutate()}>
          {test.isPending ? <Loader2Icon className="animate-spin" /> : <PlugZapIcon />} Test
        </Button>
        <Button type="button" variant="ghost" onClick={onDone}>
          Cancel
        </Button>
      </div>
    </form>
  )
}

/** The limits of one indexer. An empty field is no limit, or the setting for all torrents. */
function IndexerLimits({ indexer, onDone }: { indexer: Indexer; onDone: () => void }) {
  const queryClient = useQueryClient()
  const text = (value: number | null) => (value === null ? '' : String(value))
  const [daily, setDaily] = useState(text(indexer.dailyLimit))
  const [seeders, setSeeders] = useState(text(indexer.minSeeders))
  const [ratio, setRatio] = useState(text(indexer.seedRatioPercent))
  const [hours, setHours] = useState(text(indexer.seedHours))
  const number = (value: string) => (value.trim() === '' ? null : Math.max(0, Math.round(Number(value)) || 0))
  const save = useMutation({
    mutationFn: () =>
      api.setIndexerOptions(indexer.id, { dailyLimit: number(daily), minSeeders: number(seeders), seedRatioPercent: number(ratio), seedHours: number(hours) }),
    onSuccess: () => {
      toast.success('Saved')
      void queryClient.invalidateQueries({ queryKey: ['indexers'] })
      onDone()
    },
    onError: (error) => toast.error(error.message),
  })
  const torrents = indexer.kind !== 'newznab'
  return (
    <form
      className="grid gap-4"
      onSubmit={(event) => {
        event.preventDefault()
        save.mutate()
      }}
    >
      <p className="font-medium">Limits of {indexer.name}</p>
      <div className="grid gap-4 sm:grid-cols-2">
        <Field label="Searches a day, at most">
          {(id) => <Input id={id} type="number" min={0} placeholder="No limit" value={daily} onChange={(e) => setDaily(e.target.value)} />}
        </Field>
        {torrents && (
          <>
            <Field label="Fewest seeders">
              {(id) => <Input id={id} type="number" min={0} placeholder="1" value={seeders} onChange={(e) => setSeeders(e.target.value)} />}
            </Field>
            <Field label="Seed until this ratio (%)">
              {(id) => <Input id={id} type="number" min={0} placeholder="Default" value={ratio} onChange={(e) => setRatio(e.target.value)} />}
            </Field>
            <Field label="Seed for at most (hours)">
              {(id) => <Input id={id} type="number" min={0} placeholder="Default" value={hours} onChange={(e) => setHours(e.target.value)} />}
            </Field>
          </>
        )}
      </div>
      <p className="text-xs text-muted-foreground">
        An indexer that has used its searches for the day is left out until some are free again. One search for an anime episode can count as five.
        {torrents && ' Seeding stops when the ratio or the time is reached, whichever comes first.'}
      </p>
      <p className="text-xs text-muted-foreground">
        Last 7 days: {indexer.callsWeek} searches, {indexer.failedWeek} failed
        {indexer.averageMs > 0 ? `, an answer took ${indexer.averageMs} ms on average` : ''}.
      </p>
      <div className="flex gap-2">
        <Button type="submit" size="sm" disabled={save.isPending}>
          {save.isPending && <Loader2Icon className="animate-spin" />} Save
        </Button>
        <Button type="button" variant="ghost" size="sm" onClick={onDone}>
          Cancel
        </Button>
      </div>
    </form>
  )
}

function IndexerRow({ indexer }: { indexer: Indexer }) {
  const queryClient = useQueryClient()
  const refresh = () => void queryClient.invalidateQueries({ queryKey: ['indexers'] })
  const toggle = useMutation({
    mutationFn: (enabled: boolean) =>
      api.updateIndexer(indexer.id, {
        name: indexer.name,
        url: indexer.url,
        apiKey: '',
        enabled,
      }),
    onSuccess: refresh,
    onError: (error) => toast.error(error.message),
  })
  const remove = useMutation({
    mutationFn: () => api.deleteIndexer(indexer.id),
    onSuccess: () => {
      toast.success(`Removed ${indexer.name}`)
      refresh()
    },
    onError: (error) => toast.error(error.message),
  })
  // The server clears these once the indexer answers again or is saved.
  const backingOff = indexer.disabledUntil !== null && indexer.failures > 0
  const [editing, setEditing] = useState(false)
  const [limits, setLimits] = useState(false)
  const [advanced] = useAdvanced()
  if (limits) {
    return (
      <li className="py-4">
        <IndexerLimits indexer={indexer} onDone={() => setLimits(false)} />
      </li>
    )
  }
  if (editing) {
    return (
      <li className="py-4">
        {indexer.kind === 'definition' ? (
          <EditSiteIndexer indexer={indexer} onDone={() => setEditing(false)} />
        ) : (
          <EditIndexer indexer={indexer} onDone={() => setEditing(false)} />
        )}
      </li>
    )
  }
  return (
    <li className="flex flex-wrap items-center justify-between gap-3 py-4">
      <div className="min-w-0">
        <p className="flex flex-wrap items-center gap-2 font-medium">
          {indexer.name}
          <Badge variant="outline">{indexer.kind === 'newznab' ? 'Usenet' : 'Torrents'}</Badge>
          <Badge variant="outline">
            {{ newznab: 'Newznab', torznab: 'Torznab', nyaa: 'nyaa.si', definition: 'Site definition' }[indexer.kind] ?? indexer.kind}
          </Badge>
          {backingOff && (
            <Badge variant="secondary" className="bg-amber-500/15 text-amber-600 dark:text-amber-400">
              Paused after errors
            </Badge>
          )}
        </p>
        <p className="truncate text-xs text-muted-foreground">
          {indexer.kind === 'definition' ? indexer.url || 'the site’s usual address' : `${indexer.url} · ${indexer.hasApiKey ? 'API key saved' : 'no API key'}`}
        </p>
        {indexer.dailyLimit !== null && (
          <p className="text-xs text-muted-foreground">
            {indexer.callsToday} of {indexer.dailyLimit} searches used in the last 24 hours
          </p>
        )}
        {indexer.lastError && (
          <p className="mt-1 text-xs text-destructive">
            {indexer.lastError}
            {backingOff && ` AlphaReign will try again ${formatRelative(indexer.disabledUntil)}; turn it off and on to try now.`}
          </p>
        )}
      </div>
      <div className="flex items-center gap-2">
        <Switch
          aria-label={`Use ${indexer.name}`}
          checked={indexer.enabled}
          disabled={toggle.isPending}
          onCheckedChange={(checked) => toggle.mutate(checked)}
        />
        {advanced && (
          <Button
            variant="ghost"
            size="icon"
            aria-label={`Limits of ${indexer.name}`}
            title="Limits: searches a day, seeders, seeding"
            onClick={() => setLimits(true)}
          >
            <GaugeIcon />
          </Button>
        )}
        <Button variant="ghost" size="icon" aria-label={`Change ${indexer.name}`} title="Change its settings" onClick={() => setEditing(true)}>
          <PencilIcon />
        </Button>
        <Button variant="ghost" size="icon" aria-label={`Remove ${indexer.name}`} disabled={remove.isPending} onClick={() => remove.mutate()}>
          {remove.isPending ? <Loader2Icon className="animate-spin" /> : <Trash2Icon />}
        </Button>
      </div>
    </li>
  )
}

export function IndexersCard() {
  const indexers = useQuery({ queryKey: ['indexers'], queryFn: api.indexers })
  const [adding, setAdding] = useState<false | 'indexer' | 'site'>(false)
  const list = indexers.data?.indexers ?? []
  return (
    <Card className="bg-card/60 backdrop-blur">
      <CardHeader>
        <CardTitle>Indexers</CardTitle>
        <CardDescription>
          Where AlphaReign searches for releases: Newznab indexers for Usenet; for torrents a Torznab address, nyaa.si, or one of the torrent sites AlphaReign
          searches itself. At the same quality a Usenet release is taken first.
        </CardDescription>
      </CardHeader>
      <CardContent className="grid gap-4">
        {indexers.isError && <p className="text-sm text-destructive">Could not load indexers: {indexers.error.message}</p>}
        {list.length > 0 && (
          <ul className="divide-y divide-border/60">
            {list.map((indexer) => (
              <IndexerRow key={indexer.id} indexer={indexer} />
            ))}
          </ul>
        )}
        {adding === 'indexer' && <IndexerForm onDone={() => setAdding(false)} />}
        {adding === 'site' && <SiteIndexerForm onDone={() => setAdding(false)} />}
        {!adding && (
          <div className="flex flex-wrap gap-2">
            <Button variant="outline" onClick={() => setAdding('indexer')}>
              <PlusIcon /> Add an indexer
            </Button>
            <Button variant="outline" onClick={() => setAdding('site')}>
              <PlusIcon /> Add a torrent site
            </Button>
          </div>
        )}
      </CardContent>
    </Card>
  )
}

// ----- Usenet servers ----------------------------------------------------------

const NEW_SERVER: UsenetServerInput = {
  name: '',
  host: '',
  port: 563,
  tls: true,
  username: '',
  password: '',
  connections: 16,
  priority: 0,
  enabled: true,
}

function ServerForm({ onDone }: { onDone: () => void }) {
  const queryClient = useQueryClient()
  const [form, setForm] = useState<UsenetServerInput>(NEW_SERVER)
  const [result, setResult] = useState<{ ok: boolean; message: string } | null>(null)
  const tlsId = useId()
  const test = useMutation({
    mutationFn: () => api.testUsenetServer(form),
    onSuccess: () => setResult({ ok: true, message: 'Connected and signed in.' }),
    onError: (error) => setResult({ ok: false, message: error.message }),
  })
  const create = useMutation({
    mutationFn: () => api.createUsenetServer(form),
    onSuccess: ({ server }) => {
      toast.success(`Added ${server.name}`)
      void queryClient.invalidateQueries({ queryKey: ['usenet-servers'] })
      void queryClient.invalidateQueries({ queryKey: ['home'] })
      onDone()
    },
    onError: (error) => setResult({ ok: false, message: error.message }),
  })
  const set = (change: Partial<UsenetServerInput>) => {
    setForm({ ...form, ...change })
    setResult(null)
  }
  // The provider chosen in the first box: a known one, or "other".
  const [provider, setProvider] = useState('')
  /** Fill in what is known about the provider; the person adds the user name and the password. */
  const choose = (value: string) => {
    setProvider(value)
    const known = USENET_PROVIDERS.find((one) => one.name === value)
    set(known ? { name: known.name, host: known.host, port: 563, tls: true } : { name: '', host: '' })
  }
  function submit(event: FormEvent) {
    event.preventDefault()
    create.mutate()
  }
  return (
    <form onSubmit={submit} className="grid gap-4 rounded-xl border border-dashed border-border/70 p-4">
      <div className="grid gap-4 sm:grid-cols-6">
        <Field label="Provider" className="sm:col-span-6">
          {(id) => (
            <select id={id} required className={`${selectClass} w-full sm:w-72`} value={provider} onChange={(e) => choose(e.target.value)}>
              <option value="" disabled>
                Choose one
              </option>
              {USENET_PROVIDERS.map((known) => (
                <option key={known.name} value={known.name}>
                  {known.name}
                </option>
              ))}
              <option value="other">Another provider</option>
            </select>
          )}
        </Field>
        <Field label="Name" className="sm:col-span-2">
          {(id) => <Input id={id} required maxLength={64} placeholder="My provider" value={form.name} onChange={(e) => set({ name: e.target.value })} />}
        </Field>
        <Field label="Host" className="sm:col-span-3">
          {(id) => <Input id={id} required placeholder="news.example.com" value={form.host} onChange={(e) => set({ host: e.target.value })} />}
        </Field>
        <Field label="Port">
          {(id) => <Input id={id} required type="number" min={1} max={65535} value={form.port} onChange={(e) => set({ port: Number(e.target.value) })} />}
        </Field>
        <Field label="User name" className="sm:col-span-3">
          {(id) => <Input id={id} autoComplete="off" value={form.username} onChange={(e) => set({ username: e.target.value })} />}
        </Field>
        <Field label="Password" className="sm:col-span-3">
          {(id) => <Input id={id} type="password" autoComplete="new-password" value={form.password} onChange={(e) => set({ password: e.target.value })} />}
        </Field>
        <Field label="Connections" className="sm:col-span-2">
          {(id) => (
            <Input id={id} required type="number" min={1} max={100} value={form.connections} onChange={(e) => set({ connections: Number(e.target.value) })} />
          )}
        </Field>
        <Field label="Priority (0 is first)" className="sm:col-span-2">
          {(id) => <Input id={id} required type="number" min={0} max={99} value={form.priority} onChange={(e) => set({ priority: Number(e.target.value) })} />}
        </Field>
        <div className="flex items-center gap-3 sm:col-span-2 sm:pt-6">
          <Switch
            id={tlsId}
            checked={form.tls}
            onCheckedChange={(checked) => set({ tls: checked, port: form.port === (checked ? 119 : 563) ? (checked ? 563 : 119) : form.port })}
          />
          <Label htmlFor={tlsId}>Encrypted (TLS)</Label>
        </div>
      </div>
      <TestResult state={result} />
      <div className="flex flex-wrap gap-2">
        <Button type="submit" disabled={create.isPending}>
          {create.isPending && <Loader2Icon className="animate-spin" />} Save
        </Button>
        <Button type="button" variant="outline" disabled={test.isPending || !form.host} onClick={() => test.mutate()}>
          {test.isPending ? <Loader2Icon className="animate-spin" /> : <PlugZapIcon />} Test
        </Button>
        <Button type="button" variant="ghost" onClick={onDone}>
          Cancel
        </Button>
      </div>
    </form>
  )
}

function ServerRow({ server }: { server: UsenetServer }) {
  const queryClient = useQueryClient()
  const refresh = () => void queryClient.invalidateQueries({ queryKey: ['usenet-servers'] })
  const asInput = (enabled: boolean): UsenetServerInput => ({
    ...server,
    password: '',
    enabled,
  })
  const toggle = useMutation({
    mutationFn: (enabled: boolean) => api.updateUsenetServer(server.id, asInput(enabled)),
    onSuccess: refresh,
    onError: (error) => toast.error(error.message),
  })
  const test = useMutation({
    mutationFn: () => api.testUsenetServer(asInput(server.enabled)),
    onSuccess: () => toast.success(`${server.name}: connected and signed in`),
    onError: (error) => toast.error(`${server.name}: ${error.message}`),
  })
  const [editing, setEditing] = useState(false)
  const [username, setUsername] = useState(server.username)
  const [password, setPassword] = useState('')
  const signIn = useMutation({
    mutationFn: () =>
      api.updateUsenetServer(server.id, {
        ...asInput(server.enabled),
        username: username.trim(),
        password,
      }),
    onSuccess: () => {
      toast.success(`Saved the sign-in for ${server.name}`)
      setPassword('')
      setEditing(false)
      refresh()
    },
    onError: (error) => toast.error(error.message),
  })
  const remove = useMutation({
    mutationFn: () => api.deleteUsenetServer(server.id),
    onSuccess: () => {
      toast.success(`Removed ${server.name}`)
      refresh()
    },
    onError: (error) => toast.error(error.message),
  })
  return (
    <li className="grid gap-3 py-4">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div className="min-w-0">
          <p className="flex flex-wrap items-center gap-2 font-medium">
            {server.name}
            <Badge variant="outline">{server.priority === 0 ? 'Primary' : `Backup ${server.priority}`}</Badge>
            {!server.tls && (
              <Badge variant="secondary" className="bg-amber-500/15 text-amber-600 dark:text-amber-400">
                Not encrypted
              </Badge>
            )}
          </p>
          <p className="truncate text-xs text-muted-foreground">
            {server.host}:{server.port} · {server.connections} connections · {server.username ? `signs in as ${server.username}` : 'no sign-in'}
            {server.username && !server.hasPassword ? ' · no password saved' : ''}
          </p>
        </div>
        <div className="flex items-center gap-2">
          <Button variant="outline" size="sm" aria-expanded={editing} onClick={() => setEditing(!editing)}>
            <KeyRoundIcon /> Sign-in
          </Button>
          <Button variant="outline" size="sm" disabled={test.isPending} onClick={() => test.mutate()}>
            {test.isPending ? <Loader2Icon className="animate-spin" /> : <PlugZapIcon />} Test
          </Button>
          <Switch
            aria-label={`Use ${server.name}`}
            checked={server.enabled}
            disabled={toggle.isPending}
            onCheckedChange={(checked) => toggle.mutate(checked)}
          />
          <Button variant="ghost" size="icon" aria-label={`Remove ${server.name}`} disabled={remove.isPending} onClick={() => remove.mutate()}>
            {remove.isPending ? <Loader2Icon className="animate-spin" /> : <Trash2Icon />}
          </Button>
        </div>
      </div>
      {editing && (
        <form
          className="grid gap-4 rounded-xl border border-dashed border-border/70 p-4 sm:grid-cols-[1fr_1fr_auto] sm:items-end"
          onSubmit={(event) => {
            event.preventDefault()
            signIn.mutate()
          }}
        >
          <Field label="User name">{(id) => <Input id={id} autoComplete="off" value={username} onChange={(e) => setUsername(e.target.value)} />}</Field>
          <Field label={server.hasPassword ? 'New password (empty keeps the saved one)' : 'Password'}>
            {(id) => <Input id={id} type="password" autoComplete="new-password" value={password} onChange={(e) => setPassword(e.target.value)} />}
          </Field>
          <Button type="submit" disabled={signIn.isPending}>
            {signIn.isPending && <Loader2Icon className="animate-spin" />} Save sign-in
          </Button>
        </form>
      )}
    </li>
  )
}

export function UsenetServersCard() {
  const servers = useQuery({
    queryKey: ['usenet-servers'],
    queryFn: api.usenetServers,
  })
  const [adding, setAdding] = useState(false)
  const list = servers.data?.servers ?? []
  return (
    <Card className="bg-card/60 backdrop-blur">
      <CardHeader>
        <CardTitle>Usenet servers</CardTitle>
        <CardDescription>
          AlphaReign downloads from the primary server and asks a backup only for what the primary lacks. Passwords are stored in AlphaReign's database and are
          never shown again.
        </CardDescription>
      </CardHeader>
      <CardContent className="grid gap-4">
        {servers.isError && <p className="text-sm text-destructive">Could not load servers: {servers.error.message}</p>}
        {list.length > 0 && (
          <ul className="divide-y divide-border/60">
            {list.map((server) => (
              <ServerRow key={server.id} server={server} />
            ))}
          </ul>
        )}
        {adding ? (
          <ServerForm onDone={() => setAdding(false)} />
        ) : (
          <div>
            <Button variant="outline" onClick={() => setAdding(true)}>
              <PlusIcon /> Add a Usenet server
            </Button>
          </div>
        )}
      </CardContent>
    </Card>
  )
}

// ----- torrent trackers ---------------------------------------------------------

/** Announce addresses that AlphaReign adds to every torrent, like indexers are for searching. */
export function TrackersCard() {
  const queryClient = useQueryClient()
  const settings = useQuery({ queryKey: ['settings'], queryFn: api.settings })
  const [address, setAddress] = useState('')
  const saved = settings.data?.settings.find((s) => s.key === 'torrents.trackers')?.value
  const list = typeof saved === 'string' ? saved.split('\n').filter((line) => line.trim() !== '') : []
  const save = useMutation({
    mutationFn: (next: string[]) => api.updateSetting('torrents.trackers', next.join('\n')),
    onSuccess: (data) => {
      queryClient.setQueryData(['settings'], data)
      setAddress('')
    },
    onError: (error) => toast.error(error.message),
  })
  function submit(event: FormEvent) {
    event.preventDefault()
    // Several addresses can be pasted at once, one on each line or with spaces between.
    const added = address.split(/\s+/).filter((part) => part !== '' && !list.includes(part))
    if (added.length > 0) save.mutate([...list, ...added])
  }
  return (
    <Card className="bg-card/60 backdrop-blur">
      <CardHeader>
        <CardTitle>Torrent trackers</CardTitle>
        <CardDescription>
          Announce addresses that AlphaReign adds to every torrent it downloads, beside the torrent’s own. More trackers find more peers.
        </CardDescription>
      </CardHeader>
      <CardContent className="grid gap-4">
        {list.length > 0 && (
          <ul className="divide-y divide-border/60">
            {list.map((tracker) => (
              <li key={tracker} className="flex items-center justify-between gap-3 py-2">
                <span className="min-w-0 truncate font-mono text-sm">{tracker}</span>
                <Button
                  variant="ghost"
                  size="icon"
                  aria-label={`Remove ${tracker}`}
                  disabled={save.isPending}
                  onClick={() => save.mutate(list.filter((t) => t !== tracker))}
                >
                  <Trash2Icon />
                </Button>
              </li>
            ))}
          </ul>
        )}
        <form onSubmit={submit} className="flex flex-wrap items-end gap-2">
          <Field label="Add a tracker" className="min-w-64 flex-1">
            {(id) => <Input id={id} placeholder="udp://tracker.example:1337/announce" value={address} onChange={(e) => setAddress(e.target.value)} />}
          </Field>
          <Button type="submit" disabled={save.isPending || address.trim() === ''}>
            {save.isPending ? <Loader2Icon className="animate-spin" /> : <PlusIcon />} Add
          </Button>
        </form>
      </CardContent>
    </Card>
  )
}
