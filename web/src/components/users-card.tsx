import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { Loader2Icon, PlusIcon, SlidersHorizontalIcon, Trash2Icon } from 'lucide-react'
import { useId, useState, type FormEvent } from 'react'
import { toast } from 'sonner'
import { PersonAvatar } from '@/components/person-avatar'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Switch } from '@/components/ui/switch'
import { api, type Account, type User } from '@/lib/api'
import { formatRelative } from '@/lib/format'
import { selectClass } from '@/lib/styles'

function useUserChange() {
  const queryClient = useQueryClient()
  return {
    onSuccess: (data: { users: Account[] }) => queryClient.setQueryData(['users'], data),
    onError: (error: Error) => {
      toast.error(error.message)
    },
  }
}

function AccountRow({ account, me }: { account: Account; me: User }) {
  const change = useUserChange()
  const update = useMutation({ mutationFn: (body: Parameters<typeof api.updateUser>[1]) => api.updateUser(account.id, body), ...change })
  const remove = useMutation({ mutationFn: () => api.deleteUser(account.id), ...change })
  const [editing, setEditing] = useState(false)
  const [asking, setAsking] = useState(false)
  const [password, setPassword] = useState('')
  const [limit, setLimit] = useState(account.titleLimit ? String(account.titleLimit) : '')
  const [allLibraries, setAllLibraries] = useState(account.allLibraries)
  const [chosen, setChosen] = useState<number[]>(account.libraries)
  const [remote, setRemote] = useState(account.remoteMaxMbps === null ? '' : String(account.remoteMaxMbps))
  const [hidden, setHidden] = useState<number[]>(account.hiddenLibraries ?? [])
  const libraries = useQuery({ queryKey: ['libraries'], queryFn: api.libraries })
  const libraryList = libraries.data?.libraries ?? []
  const names = (ids: number[]) => libraryList.filter((l) => ids.includes(l.id)).map((l) => l.name)
  const seesText = account.allLibraries
    ? 'Sees every library'
    : account.libraries.length === 0
      ? 'Sees no library'
      : `Sees only ${names(account.libraries).join(', ')}`
  const leftOutText = names(account.hiddenLibraries ?? []).length > 0 ? ` · not in All libraries: ${names(account.hiddenLibraries ?? []).join(', ')}` : ''
  const ids = { password: useId(), limit: useId(), remote: useId() }
  const mine = account.id === me.id
  const name = account.displayName && account.displayName !== account.username ? `${account.displayName} (${account.username})` : account.username

  function toggleEdit() {
    if (!editing) {
      setPassword('')
      setLimit(account.titleLimit ? String(account.titleLimit) : '')
      setAllLibraries(account.allLibraries)
      setChosen(account.libraries)
      setRemote(account.remoteMaxMbps === null ? '' : String(account.remoteMaxMbps))
      setHidden(account.hiddenLibraries ?? [])
    }
    setEditing(!editing)
  }

  function save(event: FormEvent) {
    event.preventDefault()
    update.mutate(
      {
        password: password || undefined,
        titleLimit: limit.trim() === '' ? 0 : Number(limit),
        allLibraries,
        libraries: chosen,
        hiddenLibraries: hidden,
        remoteMaxMbps: remote.trim() === '' ? -1 : Number(remote),
      },
      {
        onSuccess: () => {
          toast.success(`Saved ${account.username}`)
          setPassword('')
          setEditing(false)
        },
      },
    )
  }
  return (
    <li className="grid gap-3 py-4">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <PersonAvatar person={account} className="size-9" />
        <div className="min-w-0 flex-1 basis-60">
          <p className="flex flex-wrap items-center gap-2 font-medium">
            {name}
            {account.role === 'admin' && <Badge variant="outline">Admin</Badge>}
            {mine && <Badge variant="secondary">You</Badge>}
            {account.disabled && <Badge variant="secondary">Switched off</Badge>}
          </p>
          <p className="text-xs text-muted-foreground">
            {account.activeTitles} {account.activeTitles === 1 ? 'title' : 'titles'} in progress
            {account.titleLimit ? ` of ${account.titleLimit}` : ''} ·{' '}
            {account.lastSeenAt ? `signed in ${formatRelative(account.lastSeenAt)}` : 'never signed in'}
            {account.linkedAccounts ? ` · ${account.linkedAccounts}` : ''}
            {account.hasPassword ? '' : ' · signs in with a media server'}
          </p>
          <p className={`text-xs ${account.allLibraries ? 'text-muted-foreground' : 'font-medium text-foreground'}`}>
            {seesText}
            {leftOutText}
          </p>
        </div>
        <div className="flex items-center gap-2">
          <select
            aria-label={`Role of ${account.username}`}
            className={`${selectClass} w-28`}
            value={account.role}
            disabled={update.isPending || mine}
            onChange={(e) => update.mutate({ role: e.target.value as Account['role'] })}
          >
            <option value="user">User</option>
            <option value="admin">Admin</option>
          </select>
          <Button variant="outline" size="sm" aria-expanded={editing} onClick={toggleEdit}>
            <SlidersHorizontalIcon /> Edit
          </Button>
          <Switch
            aria-label={`${account.username} may sign in`}
            checked={!account.disabled}
            disabled={update.isPending || mine}
            onCheckedChange={(checked) => update.mutate({ disabled: !checked })}
          />
          <Button variant="ghost" size="icon" aria-label={`Remove ${account.username}`} disabled={mine || remove.isPending} onClick={() => setAsking(true)}>
            {remove.isPending ? <Loader2Icon className="animate-spin" /> : <Trash2Icon />}
          </Button>
        </div>
      </div>
      {asking && (
        <div
          role="alertdialog"
          aria-label={`Remove ${account.username}`}
          className="flex flex-wrap items-center gap-2 rounded-lg border border-destructive/40 bg-destructive/10 px-3 py-2 text-sm"
        >
          <span className="min-w-0 flex-1">Remove {account.username}? Their requests end and their watched marks go. Files stay.</span>
          <Button
            variant="destructive"
            size="sm"
            disabled={remove.isPending}
            onClick={() => remove.mutate(undefined, { onSuccess: () => toast.success(`Removed ${account.username}`) })}
          >
            Remove
          </Button>
          <Button variant="ghost" size="sm" onClick={() => setAsking(false)}>
            Keep
          </Button>
        </div>
      )}
      {editing && (
        <form onSubmit={save} className="grid gap-4 rounded-xl border border-dashed border-border/70 p-4 sm:grid-cols-[1fr_1fr_auto] sm:items-end">
          <div className="grid gap-1.5">
            <Label htmlFor={ids.password}>{account.hasPassword ? 'New password (empty keeps it)' : 'Set a password'}</Label>
            <Input
              id={ids.password}
              type="password"
              autoComplete="new-password"
              minLength={10}
              value={password}
              onChange={(e) => setPassword(e.target.value)}
            />
          </div>
          <div className="grid gap-1.5">
            <Label htmlFor={ids.limit}>Titles in progress at most (empty: as everyone)</Label>
            <Input id={ids.limit} type="number" min={1} max={100000} value={limit} onChange={(e) => setLimit(e.target.value)} />
          </div>
          <div className="grid gap-1.5">
            <Label htmlFor={ids.remote}>Watching from outside the home, Mb/s at most (empty: the setting; 0: no limit)</Label>
            <Input id={ids.remote} type="number" min={0} max={1000} value={remote} onChange={(e) => setRemote(e.target.value)} />
          </div>
          <fieldset className="grid gap-3 sm:col-span-3">
            <legend className="mb-1 text-sm font-medium">Libraries {account.username} sees and watches</legend>
            <div role="radiogroup" className="flex flex-wrap gap-x-6 gap-y-2 text-sm">
              <label className="flex items-center gap-2">
                <input type="radio" name={`libraries-${account.id}`} checked={allLibraries} onChange={() => setAllLibraries(true)} />
                Every library, also ones made later
              </label>
              <label className="flex items-center gap-2">
                <input type="radio" name={`libraries-${account.id}`} checked={!allLibraries} onChange={() => setAllLibraries(false)} />
                Only the libraries ticked below
              </label>
            </div>
            <ul className="grid gap-2 rounded-lg border border-border/60 p-3 sm:grid-cols-2">
              {libraryList.map((library) => {
                const sees = allLibraries || chosen.includes(library.id)
                return (
                  <li key={library.id} className="flex flex-wrap items-center gap-x-3 gap-y-1 text-sm">
                    <label className={`flex min-w-36 items-center gap-2 ${allLibraries ? 'text-muted-foreground' : ''}`}>
                      <input
                        type="checkbox"
                        disabled={allLibraries}
                        checked={sees}
                        onChange={(e) => setChosen(e.target.checked ? [...chosen, library.id] : chosen.filter((id) => id !== library.id))}
                      />
                      {library.name}
                    </label>
                    {sees && (
                      <label className="flex items-center gap-2 text-xs text-muted-foreground">
                        <Switch
                          size="sm"
                          checked={!hidden.includes(library.id)}
                          onCheckedChange={(on) => setHidden(on ? hidden.filter((id) => id !== library.id) : [...hidden, library.id])}
                        />
                        In All libraries and on Home
                      </label>
                    )}
                  </li>
                )
              })}
            </ul>
            {!allLibraries && chosen.length === 0 && <p className="text-sm text-destructive">No library is ticked: {account.username} would see nothing.</p>}
            <p className="text-xs text-muted-foreground">
              A library {account.username} sees but is not in All libraries opens only when chosen on the Library page. They can change that themself in My
              settings.
            </p>
          </fieldset>
          <Button type="submit" disabled={update.isPending}>
            {update.isPending && <Loader2Icon className="animate-spin" />} Save
          </Button>
        </form>
      )}
    </li>
  )
}

function NewAccount() {
  const change = useUserChange()
  const [open, setOpen] = useState(false)
  const [username, setUsername] = useState('')
  const [password, setPassword] = useState('')
  const [role, setRole] = useState<Account['role']>('user')
  const ids = { username: useId(), password: useId(), role: useId() }
  const create = useMutation({ mutationFn: () => api.createUser({ username, password, role }), ...change })
  if (!open) {
    return (
      <Button variant="outline" className="w-fit" onClick={() => setOpen(true)}>
        <PlusIcon /> Add a user
      </Button>
    )
  }
  return (
    <form
      className="grid gap-4 rounded-xl border border-dashed border-border/70 p-4 sm:grid-cols-4 sm:items-end"
      onSubmit={(event) => {
        event.preventDefault()
        create.mutate(undefined, {
          onSuccess: () => {
            toast.success(`Added ${username}`)
            setUsername('')
            setPassword('')
            setOpen(false)
          },
        })
      }}
    >
      <div className="grid gap-1.5">
        <Label htmlFor={ids.username}>User name</Label>
        <Input id={ids.username} required minLength={2} maxLength={64} autoComplete="off" value={username} onChange={(e) => setUsername(e.target.value)} />
      </div>
      <div className="grid gap-1.5">
        <Label htmlFor={ids.password}>Password (10 characters or more)</Label>
        <Input
          id={ids.password}
          required
          type="password"
          minLength={10}
          autoComplete="new-password"
          value={password}
          onChange={(e) => setPassword(e.target.value)}
        />
      </div>
      <div className="grid gap-1.5">
        <Label htmlFor={ids.role}>Role</Label>
        <select id={ids.role} className={selectClass} value={role} onChange={(e) => setRole(e.target.value as Account['role'])}>
          <option value="user">User: requests and watches</option>
          <option value="admin">Admin: also changes settings</option>
        </select>
      </div>
      <div className="flex gap-2">
        <Button type="submit" disabled={create.isPending}>
          {create.isPending && <Loader2Icon className="animate-spin" />} Add
        </Button>
        <Button type="button" variant="ghost" onClick={() => setOpen(false)}>
          Cancel
        </Button>
      </div>
    </form>
  )
}

/** The people of the household and what each may do. */
export function UsersCard({ me }: { me: User }) {
  const users = useQuery({ queryKey: ['users'], queryFn: api.users })
  return (
    <Card className="bg-card/60 backdrop-blur">
      <CardHeader>
        <CardTitle>Users</CardTitle>
        <CardDescription>
          Each person has an account: you make it here, or it is made the first time they sign in with Plex or Jellyfin. A file in a just-in-time library is
          removed after the person who asked for it has watched it.
        </CardDescription>
      </CardHeader>
      <CardContent className="grid gap-4">
        {users.isError && <p className="text-sm text-destructive">Could not load the users: {users.error.message}</p>}
        <ul className="divide-y divide-border/60">
          {users.data?.users.map((account) => (
            <AccountRow key={account.id} account={account} me={me} />
          ))}
        </ul>
        <NewAccount />
      </CardContent>
    </Card>
  )
}
