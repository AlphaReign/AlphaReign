import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { Loader2Icon, PencilIcon, PlusIcon, Trash2Icon } from 'lucide-react'
import { useId, useState } from 'react'
import { Link } from 'react-router-dom'
import { toast } from 'sonner'

import { PersonAvatar } from '@/components/person-avatar'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { api, avatarUrl, type ProfileInput, type ViewerProfile } from '@/lib/api'
import { selectClass } from '@/lib/styles'

const AGES = [0, 3, 6, 7, 9, 10, 12, 13, 14, 16, 17, 18]

function PinForm({ pinSet, onDone }: { pinSet: boolean; onDone: () => void }) {
  const [pin, setPin] = useState('')
  const [current, setCurrent] = useState('')
  const ids = { pin: useId(), current: useId() }
  const save = useMutation({
    // The old PIN is only digits; anything else can only be the password.
    mutationFn: () => api.setProfilePin(pin, !pinSet ? {} : /^\d{4,8}$/.test(current) ? { current } : { password: current }),
    onSuccess: () => {
      toast.success(pinSet ? 'The PIN is changed' : 'The PIN is set')
      setPin('')
      setCurrent('')
      onDone()
    },
    onError: (error) => toast.error(error.message),
  })
  return (
    <form
      className="grid gap-4 sm:grid-cols-[1fr_1fr_auto] sm:items-end"
      onSubmit={(event) => {
        event.preventDefault()
        save.mutate()
      }}
    >
      {pinSet && (
        <div className="grid gap-1.5">
          <Label htmlFor={ids.current}>PIN until now, or your password</Label>
          <Input id={ids.current} required type="password" autoComplete="off" value={current} onChange={(e) => setCurrent(e.target.value)} />
        </div>
      )}
      <div className="grid gap-1.5">
        <Label htmlFor={ids.pin}>{pinSet ? 'New PIN' : 'PIN'} (4 to 8 digits)</Label>
        <Input
          id={ids.pin}
          required
          type="password"
          inputMode="numeric"
          autoComplete="off"
          pattern="[0-9]{4,8}"
          maxLength={8}
          value={pin}
          onChange={(e) => setPin(e.target.value.replace(/\D/g, ''))}
        />
      </div>
      <Button type="submit" variant={pinSet ? 'outline' : 'default'} disabled={save.isPending}>
        {save.isPending && <Loader2Icon className="animate-spin" />} {pinSet ? 'Change the PIN' : 'Set the PIN'}
      </Button>
    </form>
  )
}

function ProfileForm({ profile, onDone }: { profile: ViewerProfile | null; onDone: () => void }) {
  const queryClient = useQueryClient()
  const libraries = useQuery({ queryKey: ['libraries'], queryFn: api.libraries, staleTime: 60_000 })
  const ready = useQuery({ queryKey: ['avatars-ready'], queryFn: api.readyAvatars, staleTime: Infinity })
  const [form, setForm] = useState<ProfileInput>({
    name: profile?.name ?? '',
    maxAge: profile ? (profile.maxAge ?? null) : 9,
    showUnrated: profile?.showUnrated ?? false,
    // Nothing is chosen for a new one: the grown-up decides what is for children.
    libraries: profile ? (profile.libraries ?? null) : [],
    avatar: profile?.avatar?.id ?? null,
  })
  const change = (part: Partial<ProfileInput>) => setForm((old) => ({ ...old, ...part }))
  const ids = { name: useId(), age: useId() }
  const save = useMutation({
    mutationFn: () => (profile ? api.updateProfile(profile.id, form) : api.createProfile(form)),
    onSuccess: () => {
      toast.success(`${form.name} is saved`)
      void queryClient.invalidateQueries({ queryKey: ['profiles'] })
      onDone()
    },
    onError: (error) => toast.error(error.message),
  })
  const all = libraries.data?.libraries ?? []
  const chosen = form.libraries ?? all.map((l) => l.id)
  return (
    <form
      className="grid gap-5 rounded-xl border border-border/60 p-4"
      onSubmit={(event) => {
        event.preventDefault()
        save.mutate()
      }}
    >
      <div className="grid gap-4 sm:grid-cols-2">
        <div className="grid gap-1.5">
          <Label htmlFor={ids.name}>Name</Label>
          <Input id={ids.name} required maxLength={40} className="h-9" value={form.name} onChange={(e) => change({ name: e.target.value })} />
        </div>
        <div className="grid gap-1.5">
          <Label htmlFor={ids.age}>Shows what is rated for</Label>
          <select
            id={ids.age}
            className={selectClass}
            value={form.maxAge ?? ''}
            onChange={(e) => change({ maxAge: e.target.value === '' ? null : Number(e.target.value) })}
          >
            {[...new Set([...AGES, ...(form.maxAge === null ? [] : [form.maxAge])])]
              .sort((a, b) => a - b)
              .map((age) => (
                <option key={age} value={age}>
                  {age === 0 ? 'Everyone (0)' : `Up to age ${age}`}
                </option>
              ))}
            <option value="">Any age</option>
          </select>
        </div>
      </div>
      <fieldset className="grid gap-2">
        <legend className="mb-2 text-sm font-medium">Libraries</legend>
        <div className="flex flex-wrap gap-x-5 gap-y-2">
          {all.map((library) => (
            <label key={library.id} className="flex items-center gap-2 text-sm">
              <input
                type="checkbox"
                checked={chosen.includes(library.id)}
                onChange={(e) => change({ libraries: e.target.checked ? [...chosen, library.id] : chosen.filter((id) => id !== library.id) })}
              />
              {library.name}
            </label>
          ))}
        </div>
        {chosen.length === 0 && <p className="text-xs text-muted-foreground">Choose at least one.</p>}
      </fieldset>
      <label className="flex items-start gap-2 text-sm">
        <input type="checkbox" className="mt-0.5" checked={form.showUnrated} onChange={(e) => change({ showUnrated: e.target.checked })} />
        <span>
          Show titles without an age rating
          <span className="block text-xs text-muted-foreground">Off is the safe choice: nobody has said who they are for.</span>
        </span>
      </label>
      <div role="group" aria-label="Picture" className="flex flex-wrap gap-2">
        {(ready.data?.avatars ?? []).map((avatar) => (
          <button
            key={avatar.id}
            type="button"
            aria-label={avatar.id}
            aria-pressed={form.avatar === avatar.id}
            onClick={() => change({ avatar: avatar.id })}
            className="size-11 overflow-hidden rounded-lg ring-offset-2 ring-offset-background outline-none focus-visible:ring-2 focus-visible:ring-ring aria-pressed:ring-2 aria-pressed:ring-primary"
          >
            <img src={avatarUrl(avatar)} alt="" className="size-full" />
          </button>
        ))}
      </div>
      <div className="flex gap-2">
        <Button type="submit" disabled={save.isPending || chosen.length === 0}>
          {save.isPending && <Loader2Icon className="animate-spin" />} Save
        </Button>
        <Button type="button" variant="ghost" onClick={onDone}>
          Cancel
        </Button>
      </div>
    </form>
  )
}

function limits(profile: ViewerProfile, names: Map<number, string>): string {
  const age = profile.maxAge == null ? 'any age' : profile.maxAge === 0 ? 'rated for everyone' : `up to age ${profile.maxAge}`
  const libraries = profile.libraries ? profile.libraries.map((id) => names.get(id) ?? 'a removed library').join(', ') : 'every library'
  return `${libraries}, ${age}${profile.showUnrated ? ', also without a rating' : ''}`
}

/** A grown-up sets up profiles for children under their own account. */
export function ChildProfilesCard() {
  const queryClient = useQueryClient()
  const list = useQuery({ queryKey: ['profiles'], queryFn: api.profiles })
  const libraries = useQuery({ queryKey: ['libraries'], queryFn: api.libraries, staleTime: 60_000 })
  const [open, setOpen] = useState<number | 'new' | null>(null)
  const [asking, setAsking] = useState<number | null>(null)
  const refresh = () => void queryClient.invalidateQueries({ queryKey: ['profiles'] })
  const remove = useMutation({
    mutationFn: api.removeProfile,
    onSuccess: () => {
      toast.success('The profile is removed')
      setAsking(null)
      refresh()
    },
    onError: (error) => toast.error(error.message),
  })
  if (!list.data) return null
  const children = list.data.profiles.filter((p) => p.child)
  const names = new Map((libraries.data?.libraries ?? []).map((l) => [l.id, l.name]))
  return (
    <Card className="bg-card/60 backdrop-blur">
      <CardHeader>
        <CardTitle>Children’s profiles</CardTitle>
        <CardDescription>
          A child sees only the libraries you choose, up to an age, and cannot add or request anything. To leave the profile you type a PIN.
        </CardDescription>
      </CardHeader>
      <CardContent className="grid gap-5">
        {children.length > 0 && (
          <ul className="divide-y divide-border/60">
            {children.map((profile) =>
              open === profile.id ? (
                <li key={profile.id} className="py-3">
                  <ProfileForm profile={profile} onDone={() => setOpen(null)} />
                </li>
              ) : (
                <li key={profile.id} className="flex flex-wrap items-center gap-3 py-3">
                  <PersonAvatar person={{ username: profile.name, displayName: null, avatar: profile.avatar }} className="size-10" />
                  <div className="min-w-0 flex-1 basis-48">
                    <p className="font-medium">{profile.name}</p>
                    <p className="text-xs text-muted-foreground">Sees {limits(profile, names)}</p>
                  </div>
                  {asking === profile.id ? (
                    <div className="flex items-center gap-2 text-sm">
                      Remove, with what {profile.name} watched?
                      <Button size="sm" variant="destructive" disabled={remove.isPending} onClick={() => remove.mutate(profile.id)}>
                        Remove
                      </Button>
                      <Button size="sm" variant="ghost" onClick={() => setAsking(null)}>
                        Keep
                      </Button>
                    </div>
                  ) : (
                    <div className="flex gap-1">
                      <Button size="icon" variant="ghost" aria-label={`Change ${profile.name}`} onClick={() => setOpen(profile.id)}>
                        <PencilIcon />
                      </Button>
                      <Button size="icon" variant="ghost" aria-label={`Remove ${profile.name}`} onClick={() => setAsking(profile.id)}>
                        <Trash2Icon />
                      </Button>
                    </div>
                  )}
                </li>
              ),
            )}
          </ul>
        )}
        {!list.data.pinSet ? (
          <div className="grid gap-3">
            <p className="text-sm text-muted-foreground">Start with a PIN only the grown-ups know.</p>
            <PinForm pinSet={false} onDone={refresh} />
          </div>
        ) : open === 'new' ? (
          <ProfileForm profile={null} onDone={() => setOpen(null)} />
        ) : (
          <div className="flex flex-wrap gap-2">
            <Button size="sm" onClick={() => setOpen('new')}>
              <PlusIcon /> Add a child’s profile
            </Button>
            {children.length > 0 && (
              <Button size="sm" variant="outline" render={<Link to="/who" />}>
                Who’s watching?
              </Button>
            )}
          </div>
        )}
        {list.data.pinSet && <PinForm pinSet onDone={refresh} />}
      </CardContent>
    </Card>
  )
}
