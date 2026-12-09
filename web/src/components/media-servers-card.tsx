import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { ExternalLinkIcon, Loader2Icon, PlugZapIcon, PlusIcon, RefreshCwIcon, Trash2Icon } from 'lucide-react'
import { useId, useState, type FormEvent } from 'react'
import { toast } from 'sonner'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Switch } from '@/components/ui/switch'
import { api, type MediaServer, type MediaServerInfo, type MediaServerInput, type User } from '@/lib/api'
import { selectClass } from '@/lib/styles'

const KIND_NAME = { plex: 'Plex', jellyfin: 'Jellyfin' } as const

/** Add a Plex server by signing in at plex.tv. AlphaReign never sees the Plex password. */
function PlexSignIn({ onDone }: { onDone: () => void }) {
  const queryClient = useQueryClient()
  const [pin, setPin] = useState<{ id: number; authUrl: string } | null>(null)
  const [error, setError] = useState<string | null>(null)
  const start = useMutation({
    mutationFn: api.plexSignIn,
    onSuccess: ({ signIn }) => {
      setPin(signIn)
      setError(null)
      window.open(signIn.authUrl, '_blank', 'noopener')
    },
    onError: (e) => setError(e.message),
  })
  // Ask every two seconds until the person has approved the sign-in at plex.tv.
  const servers = useQuery({
    queryKey: ['plex-sign-in', pin?.id],
    queryFn: () => api.plexSignInServers(pin!.id),
    enabled: pin !== null,
    retry: false,
    refetchInterval: (query) => (query.state.data?.approved || query.state.error ? false : 2000),
  })
  const add = useMutation({
    mutationFn: (server: { id: string; name: string }) => api.plexSignInAdd(pin!.id, { serverId: server.id, name: server.name }),
    onSuccess: ({ mediaServer }) => {
      toast.success(`Added ${mediaServer.name}. Now link its libraries below.`)
      void queryClient.invalidateQueries({ queryKey: ['media-servers'] })
      void queryClient.invalidateQueries({ queryKey: ['home'] })
      onDone()
    },
    onError: (e) => setError(e.message),
  })
  const shown = error ?? servers.error?.message ?? null
  const approved = servers.data?.approved ?? false
  const list = servers.data?.servers ?? []
  return (
    <div className="grid gap-3">
      {!approved && (
        <div className="flex flex-wrap items-center gap-3">
          <Button type="button" disabled={start.isPending} onClick={() => start.mutate()}>
            {start.isPending ? <Loader2Icon className="animate-spin" /> : <ExternalLinkIcon />} Sign in with Plex
          </Button>
          {pin && !shown && (
            <p role="status" className="flex items-center gap-2 text-sm text-muted-foreground">
              <Loader2Icon className="size-4 animate-spin" /> Waiting for you to approve the sign-in at plex.tv.{' '}
              <a className="underline" href={pin.authUrl} target="_blank" rel="noreferrer">
                Open the page again
              </a>
            </p>
          )}
        </div>
      )}
      {approved && list.length === 0 && <p className="text-sm text-muted-foreground">This Plex account has no servers.</p>}
      {approved && list.length > 0 && (
        <ul className="divide-y divide-border/60 rounded-lg border border-border/60">
          {list.map((server) => (
            <li key={server.id} className="flex flex-wrap items-center justify-between gap-3 px-3 py-2">
              <div className="min-w-0">
                <p className="flex items-center gap-2 text-sm font-medium">
                  {server.name}
                  {!server.owned && <Badge variant="secondary">Shared with you</Badge>}
                </p>
                <p className="text-xs text-muted-foreground">
                  {server.connections.length} {server.connections.length === 1 ? 'address' : 'addresses'}; AlphaReign uses the first that answers.
                </p>
              </div>
              <Button type="button" size="sm" disabled={!server.owned || add.isPending} onClick={() => add.mutate(server)}>
                {add.isPending && add.variables?.id === server.id && <Loader2Icon className="animate-spin" />} Add
              </Button>
            </li>
          ))}
        </ul>
      )}
      {shown && (
        <p role="alert" className="rounded-lg border border-destructive/30 bg-destructive/10 px-3 py-2 text-sm text-destructive">
          {shown}
        </p>
      )}
      <p className="text-xs text-muted-foreground">
        Sign in with the account that owns the server. AlphaReign keeps the server’s token only, and sees the owner’s viewing; other Plex users come in a later
        phase.
      </p>
    </div>
  )
}

function ServerForm({ onDone }: { onDone: () => void }) {
  const queryClient = useQueryClient()
  const [manual, setManual] = useState(false)
  const ids = { kind: useId(), name: useId(), url: useId(), token: useId() }
  const [form, setForm] = useState<MediaServerInput>({
    kind: 'plex',
    name: '',
    url: '',
    token: '',
    enabled: true,
  })
  const [found, setFound] = useState<MediaServerInfo | null>(null)
  const [error, setError] = useState<string | null>(null)
  const set = (change: Partial<MediaServerInput>) => {
    setForm({ ...form, ...change })
    setFound(null)
    setError(null)
  }
  const test = useMutation({
    mutationFn: () => api.testMediaServer(form),
    onSuccess: ({ server }) => {
      setFound(server)
      setError(null)
      if (!form.name) setForm({ ...form, name: server.name })
    },
    onError: (e) => setError(e.message),
  })
  const create = useMutation({
    mutationFn: () => api.createMediaServer(form),
    onSuccess: ({ mediaServer }) => {
      toast.success(`Added ${mediaServer.name}. Now link its libraries below.`)
      void queryClient.invalidateQueries({ queryKey: ['media-servers'] })
      void queryClient.invalidateQueries({ queryKey: ['home'] })
      onDone()
    },
    onError: (e) => setError(e.message),
  })
  function submit(event: FormEvent) {
    event.preventDefault()
    create.mutate()
  }
  if (form.kind === 'plex' && !manual) {
    return (
      <div className="grid gap-4 rounded-xl border border-dashed border-border/70 p-4">
        <div className="grid gap-1.5 sm:max-w-48">
          <Label htmlFor={ids.kind}>Kind</Label>
          <select
            id={ids.kind}
            className={selectClass}
            value={form.kind}
            onChange={(e) => set({ kind: e.target.value as MediaServerInput['kind'], token: '' })}
          >
            <option value="plex">Plex</option>
            <option value="jellyfin">Jellyfin</option>
          </select>
        </div>
        <PlexSignIn onDone={onDone} />
        <div className="flex flex-wrap gap-2">
          <Button type="button" variant="outline" size="sm" onClick={() => setManual(true)}>
            Type an address and token instead
          </Button>
          <Button type="button" variant="ghost" size="sm" onClick={onDone}>
            Cancel
          </Button>
        </div>
      </div>
    )
  }
  return (
    <form onSubmit={submit} className="grid gap-4 rounded-xl border border-dashed border-border/70 p-4">
      <div className="grid gap-4 sm:grid-cols-6">
        <div className="grid gap-1.5 sm:col-span-2">
          <Label htmlFor={ids.kind}>Kind</Label>
          <select
            id={ids.kind}
            className={selectClass}
            value={form.kind}
            onChange={(e) => set({ kind: e.target.value as MediaServerInput['kind'], token: '' })}
          >
            <option value="plex">Plex</option>
            <option value="jellyfin">Jellyfin</option>
          </select>
        </div>
        <div className="grid gap-1.5 sm:col-span-4">
          <Label htmlFor={ids.url}>Address</Label>
          <Input
            id={ids.url}
            required
            type="url"
            placeholder={form.kind === 'plex' ? 'http://192.168.1.10:32400' : 'http://192.168.1.10:8096'}
            value={form.url}
            onChange={(e) => set({ url: e.target.value })}
          />
        </div>
        <div className="grid gap-1.5 sm:col-span-4">
          <Label htmlFor={ids.token}>{form.kind === 'plex' ? 'Plex token' : 'Jellyfin API key'}</Label>
          <Input id={ids.token} required type="password" autoComplete="off" value={form.token} onChange={(e) => set({ token: e.target.value })} />
        </div>
        <div className="grid gap-1.5 sm:col-span-2">
          <Label htmlFor={ids.name}>Name</Label>
          <Input
            id={ids.name}
            required
            maxLength={64}
            placeholder="Living room"
            value={form.name}
            onChange={(e) => setForm({ ...form, name: e.target.value })}
          />
        </div>
      </div>
      <p className="text-xs text-muted-foreground">
        {form.kind === 'plex'
          ? 'Use the token of the server owner. With it AlphaReign sees the owner’s viewing only; other Plex users come in a later phase.'
          : 'Create an API key in Jellyfin under Dashboard, API Keys.'}
      </p>
      {found && (
        <p role="status" className="rounded-lg border border-emerald-500/30 bg-emerald-500/10 px-3 py-2 text-sm">
          Connected to {found.name} (version {found.version}): {found.libraries.length} libraries, {found.users.length}{' '}
          {found.users.length === 1 ? 'user' : 'users'}.
        </p>
      )}
      {error && (
        <p role="alert" className="rounded-lg border border-destructive/30 bg-destructive/10 px-3 py-2 text-sm text-destructive">
          {error}
        </p>
      )}
      <div className="flex flex-wrap gap-2">
        <Button type="submit" disabled={create.isPending}>
          {create.isPending && <Loader2Icon className="animate-spin" />} Save
        </Button>
        <Button type="button" variant="outline" disabled={test.isPending || !form.url || !form.token} onClick={() => test.mutate()}>
          {test.isPending ? <Loader2Icon className="animate-spin" /> : <PlugZapIcon />} Test
        </Button>
        <Button type="button" variant="ghost" onClick={onDone}>
          Cancel
        </Button>
      </div>
    </form>
  )
}

function ServerRow({ server, user }: { server: MediaServer; user: User }) {
  const queryClient = useQueryClient()
  const refresh = () => void queryClient.invalidateQueries({ queryKey: ['media-servers'] })
  const libraries = useQuery({
    queryKey: ['libraries'],
    queryFn: api.libraries,
  })
  const options = useQuery({
    // The address is part of the key: a new server can get the number of one that was removed.
    queryKey: ['media-server-options', server.id, server.url],
    queryFn: () => api.mediaServerOptions(server.id),
    enabled: server.enabled,
    retry: false,
    staleTime: 60_000,
  })
  const save = useMutation({
    mutationFn: (body: Parameters<typeof api.setMediaServerLinks>[1]) => api.setMediaServerLinks(server.id, body),
    onSuccess: () => {
      toast.success('Saved')
      refresh()
    },
    onError: (e) => toast.error(e.message),
  })
  const toggle = useMutation({
    mutationFn: (enabled: boolean) =>
      api.updateMediaServer(server.id, {
        kind: server.kind,
        name: server.name,
        url: server.url,
        token: '',
        enabled,
      }),
    onSuccess: refresh,
    onError: (e) => toast.error(e.message),
  })
  const remove = useMutation({
    mutationFn: () => api.deleteMediaServer(server.id),
    onSuccess: () => {
      toast.success(`Removed ${server.name}`)
      refresh()
    },
    onError: (e) => toast.error(e.message),
  })
  const info = options.data?.server
  const myAccount = server.accounts.find((a) => a.userId === user.id)
  return (
    <li className="grid gap-4 py-4">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div className="min-w-0">
          <p className="flex flex-wrap items-center gap-2 font-medium">
            {server.name}
            <Badge variant="outline">{KIND_NAME[server.kind]}</Badge>
          </p>
          <p className="truncate text-xs text-muted-foreground">{server.url}</p>
          {(server.lastError || options.isError) && <p className="mt-1 text-xs text-destructive">{server.lastError ?? options.error?.message}</p>}
        </div>
        <div className="flex items-center gap-2">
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
      {info && (
        <div className="grid gap-3 rounded-xl bg-muted/40 p-4 text-sm">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <span>Your account on this server</span>
            <select
              aria-label={`Your account on ${server.name}`}
              className={`${selectClass} w-56`}
              value={myAccount?.serverUserId ?? ''}
              disabled={save.isPending}
              onChange={(e) => {
                const chosen = info.users.find((u) => u.id === e.target.value)
                save.mutate({
                  account: {
                    serverUserId: chosen?.id ?? null,
                    serverUsername: chosen?.name ?? '',
                  },
                })
              }}
            >
              <option value="">Not linked</option>
              {info.users.map((u) => (
                <option key={u.id} value={u.id}>
                  {u.name}
                </option>
              ))}
            </select>
          </div>
          {(libraries.data?.libraries ?? []).map((library) => (
            <div key={library.id} className="flex flex-wrap items-center justify-between gap-2">
              <span>
                AlphaReign library <span className="font-medium">{library.name}</span> is shown as
              </span>
              <select
                aria-label={`Library on ${server.name} that shows ${library.name}`}
                className={`${selectClass} w-56`}
                value={server.links.find((l) => l.libraryId === library.id)?.serverKey ?? ''}
                disabled={save.isPending}
                onChange={(e) =>
                  save.mutate({
                    libraries: [
                      {
                        libraryId: library.id,
                        serverKey: e.target.value || null,
                      },
                    ],
                  })
                }
              >
                <option value="">Not shown on this server</option>
                {info.libraries
                  .filter((l) => l.kind === (library.kind === 'anime' ? 'series' : library.kind) || l.kind === 'other')
                  .map((l) => (
                    <option key={l.key} value={l.key}>
                      {l.name}
                    </option>
                  ))}
              </select>
            </div>
          ))}
          {(!myAccount || server.links.length === 0) && (
            <p className="text-xs text-amber-600 dark:text-amber-400">
              Link your account and at least one library. Until then AlphaReign cannot tell what you have watched here.
            </p>
          )}
        </div>
      )}
      {options.isPending && server.enabled && <p className="text-xs text-muted-foreground">Asking the server for its libraries…</p>}
    </li>
  )
}

/** The address a media server calls so AlphaReign learns at once that something was watched. */
function WebhookAddress() {
  const webhook = useQuery({ queryKey: ['webhook-address'], queryFn: api.webhookAddress, staleTime: Infinity })
  if (!webhook.data) return null
  const address = `${window.location.origin}${webhook.data.path}`
  return (
    <div className="rounded-xl border border-border/60 p-3 text-sm">
      <p className="font-medium">Know at once what was watched</p>
      <p className="mt-1 text-xs text-muted-foreground">
        AlphaReign asks the servers once a minute. To be told at once, add this address as a webhook: in Plex under Settings, Webhooks (needs Plex Pass), in
        Jellyfin with the Webhook plugin. If the server reaches AlphaReign under another name, change the first part of the address.
      </p>
      <div className="mt-2 flex gap-2">
        <Input readOnly value={address} aria-label="Webhook address" className="font-mono text-xs" onFocus={(e) => e.target.select()} />
        <Button
          variant="outline"
          onClick={() => {
            void navigator.clipboard.writeText(address).then(() => toast.success('Copied'))
          }}
        >
          Copy
        </Button>
      </div>
    </div>
  )
}

export function MediaServersCard({ user }: { user: User }) {
  const servers = useQuery({
    queryKey: ['media-servers'],
    queryFn: api.mediaServers,
  })
  const [adding, setAdding] = useState(false)
  const sync = useMutation({
    mutationFn: api.syncMediaServers,
    onSuccess: ({ report }) => {
      if (report.errors.length > 0) toast.error(report.errors.join(' '))
      else if (report.servers === 0) toast.message('No server has both an account and a library linked yet.')
      else toast.success(`Checked ${report.servers} ${report.servers === 1 ? 'server' : 'servers'}: ${report.newlyWatched} newly watched.`)
    },
    onError: (e) => toast.error(e.message),
  })
  const list = servers.data?.mediaServers ?? []
  return (
    <Card className="bg-card/60 backdrop-blur">
      <CardHeader>
        <CardTitle>Media servers</CardTitle>
        <CardDescription>
          AlphaReign tells Plex and Jellyfin to rescan when a file arrives or goes, and reads from them what you have watched. Point the server's library at the
          same folder as the AlphaReign library. Played marks are read once a minute.
        </CardDescription>
      </CardHeader>
      <CardContent className="grid gap-4">
        {servers.isError && <p className="text-sm text-destructive">Could not load media servers: {servers.error.message}</p>}
        {list.length > 0 && (
          <ul className="divide-y divide-border/60">
            {list.map((server) => (
              <ServerRow key={server.id} server={server} user={user} />
            ))}
          </ul>
        )}
        {adding ? (
          <ServerForm onDone={() => setAdding(false)} />
        ) : (
          <div className="flex flex-wrap gap-2">
            <Button variant="outline" onClick={() => setAdding(true)}>
              <PlusIcon /> Add a media server
            </Button>
            {list.length > 0 && (
              <Button variant="ghost" disabled={sync.isPending} onClick={() => sync.mutate()}>
                {sync.isPending ? <Loader2Icon className="animate-spin" /> : <RefreshCwIcon />} Check what was watched now
              </Button>
            )}
          </div>
        )}
        {list.length > 0 && <WebhookAddress />}
      </CardContent>
    </Card>
  )
}
