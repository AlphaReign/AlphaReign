import { useMutation, useQuery } from '@tanstack/react-query'
import { Loader2Icon, LockIcon } from 'lucide-react'
import { useId, useState } from 'react'
import { Link } from 'react-router-dom'

import { PersonAvatar } from '@/components/person-avatar'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { api, type ViewerProfile } from '@/lib/api'
import { broadcastSessionChange } from '@/lib/session-sync'

/** "Who's watching?": choose a profile. The PIN is asked by the server, not only here. */
export function WhoPage() {
  const list = useQuery({ queryKey: ['profiles'], queryFn: api.profiles })
  const [chosen, setChosen] = useState<ViewerProfile | null>(null)
  const [pin, setPin] = useState('')
  const pinId = useId()
  const enter = useMutation({
    mutationFn: ({ profile, given }: { profile: ViewerProfile; given?: string }) => api.enterProfile(profile.id, given),
    // Everything on the page was another person's.
    onSuccess: () => {
      broadcastSessionChange()
      window.location.assign('/')
    },
    onError: () => setPin(''),
  })
  const needsPin = (profile: ViewerProfile) => profile.locked || list.data?.leavePinNeeded === true
  const choose = (profile: ViewerProfile) => {
    if (profile.current) return window.location.assign('/')
    enter.reset()
    setPin('')
    if (needsPin(profile)) setChosen(profile)
    else enter.mutate({ profile })
  }
  return (
    <main className="ar-backdrop flex min-h-svh flex-col items-center justify-center gap-10 bg-background p-6 text-center">
      <h1 className="text-3xl font-semibold tracking-tight">Who’s watching?</h1>
      {list.isPending && <Loader2Icon className="size-6 animate-spin text-muted-foreground" aria-label="Loading" />}
      {list.isError && <p className="text-sm text-destructive">{list.error.message}</p>}
      <ul className="flex max-w-3xl flex-wrap justify-center gap-6">
        {(list.data?.profiles ?? []).map((profile) => (
          <li key={profile.id}>
            <button
              type="button"
              disabled={enter.isPending}
              aria-pressed={chosen?.id === profile.id}
              onClick={() => choose(profile)}
              className="group grid w-28 justify-items-center gap-2 rounded-2xl p-2 outline-none ring-ring transition hover:bg-muted/50 focus-visible:ring-2 aria-pressed:bg-muted"
            >
              <PersonAvatar person={{ username: profile.name, displayName: null, avatar: profile.avatar }} className="size-24 text-3xl" />
              <span className="flex max-w-full items-center gap-1 text-sm font-medium">
                <span className="truncate">{profile.name}</span>
                {needsPin(profile) && !profile.current && <LockIcon className="size-3 shrink-0 text-muted-foreground" aria-label="asks for the PIN" />}
              </span>
              {profile.current && <span className="text-xs text-muted-foreground">Watching now</span>}
            </button>
          </li>
        ))}
      </ul>
      {chosen && (
        <form
          className="grid w-full max-w-60 gap-3 text-left"
          onSubmit={(event) => {
            event.preventDefault()
            enter.mutate({ profile: chosen, given: pin })
          }}
        >
          <Label htmlFor={pinId}>PIN for {chosen.name}</Label>
          <Input
            id={pinId}
            autoFocus
            required
            type="password"
            inputMode="numeric"
            autoComplete="off"
            pattern="[0-9]{4,8}"
            maxLength={8}
            className="h-11 text-center text-xl tracking-[0.4em]"
            value={pin}
            onChange={(event) => setPin(event.target.value.replace(/\D/g, ''))}
          />
          {enter.isError && (
            <p role="alert" className="text-sm text-destructive">
              {enter.error.message}
            </p>
          )}
          <Button type="submit" disabled={enter.isPending || pin.length < 4}>
            {enter.isPending && <Loader2Icon className="animate-spin" />} Go on
          </Button>
          <p className="text-xs text-muted-foreground">Forgotten? Sign out, sign in again with your password, and change the PIN under My settings.</p>
        </form>
      )}
      {enter.isError && !chosen && <p className="text-sm text-destructive">{enter.error.message}</p>}
      <Button variant="ghost" size="sm" render={<Link to="/" />}>
        Back
      </Button>
    </main>
  )
}
