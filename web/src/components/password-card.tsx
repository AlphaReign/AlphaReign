import { useMutation } from '@tanstack/react-query'
import { Loader2Icon } from 'lucide-react'
import { useId, useState } from 'react'
import { toast } from 'sonner'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { api } from '@/lib/api'

/** Change your own password, or set one when you have only signed in with Plex or Jellyfin so far. */
export function PasswordCard() {
  const [current, setCurrent] = useState('')
  const [next, setNext] = useState('')
  const ids = { current: useId(), next: useId() }
  const change = useMutation({
    mutationFn: () => api.changePassword(current, next),
    onSuccess: () => {
      toast.success('Your password is changed')
      setCurrent('')
      setNext('')
    },
    onError: (error) => toast.error(error.message),
  })
  return (
    <Card className="bg-card/60 backdrop-blur">
      <CardHeader>
        <CardTitle>Password</CardTitle>
        <CardDescription>
          For signing in with your AlphaReign user name. If you sign in with Plex or Jellyfin you have none yet: leave the first field empty to set one.
        </CardDescription>
      </CardHeader>
      <CardContent>
        <form
          className="grid gap-4 sm:grid-cols-[1fr_1fr_auto] sm:items-end"
          onSubmit={(event) => {
            event.preventDefault()
            change.mutate()
          }}
        >
          <div className="grid gap-1.5">
            <Label htmlFor={ids.current}>Current password</Label>
            <Input id={ids.current} type="password" autoComplete="current-password" value={current} onChange={(e) => setCurrent(e.target.value)} />
          </div>
          <div className="grid gap-1.5">
            <Label htmlFor={ids.next}>New password (10 characters or more)</Label>
            <Input id={ids.next} required type="password" minLength={10} autoComplete="new-password" value={next} onChange={(e) => setNext(e.target.value)} />
          </div>
          <Button type="submit" disabled={change.isPending}>
            {change.isPending && <Loader2Icon className="animate-spin" />} Change
          </Button>
        </form>
      </CardContent>
    </Card>
  )
}
