import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { Loader2Icon, MonitorSmartphoneIcon, XIcon } from 'lucide-react'
import { useId, useState } from 'react'
import { useSearchParams } from 'react-router-dom'
import { toast } from 'sonner'

import { Button } from '@/components/ui/button'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { api } from '@/lib/api'
import { formatRelative } from '@/lib/format'

/** Apps signed in to this account, and the code a TV shows to sign it in. */
export function DevicesCard({ isAdmin }: { isAdmin: boolean }) {
  const queryClient = useQueryClient()
  const devices = useQuery({ queryKey: ['devices'], queryFn: api.devices })
  // The QR code on a TV opens /account?device=ABCD-2345. It only fills in the field: the person
  // still presses the button, as anybody can send such a link.
  const [params, setParams] = useSearchParams()
  const [linked] = useState(() =>
    (params.get('device') ?? '')
      .replace(/[^a-z0-9-]/gi, '')
      .slice(0, 9)
      .toUpperCase(),
  )
  const [code, setCode] = useState(linked)
  const codeId = useId()
  const confirm = useMutation({
    mutationFn: () => api.confirmDeviceCode(code),
    onSuccess: ({ name }) => {
      toast.success(`${name} is signed in`)
      setCode('')
      setParams({}, { replace: true })
      // The TV picks its token up on its next ask, within a few seconds.
      setTimeout(() => void queryClient.invalidateQueries({ queryKey: ['devices'] }), 4000)
    },
    onError: (error) => toast.error(error.message),
  })
  const revoke = useMutation({
    mutationFn: api.revokeDevice,
    onSuccess: () => {
      toast.success('The device is signed out')
      void queryClient.invalidateQueries({ queryKey: ['devices'] })
    },
    onError: (error) => toast.error(error.message),
  })
  const list = devices.data?.devices ?? []
  return (
    <Card className="bg-card/60 backdrop-blur">
      <CardHeader>
        <CardTitle>Devices</CardTitle>
        <CardDescription>
          Apps on phones, tablets and TVs that are signed in as you{isAdmin ? ' (as the admin you see everyone’s)' : ''}. Signing one out stops it at once.
        </CardDescription>
      </CardHeader>
      <CardContent className="grid gap-5">
        <form
          className="grid gap-3 sm:grid-cols-[1fr_auto] sm:items-end"
          onSubmit={(event) => {
            event.preventDefault()
            confirm.mutate()
          }}
        >
          <div className="grid gap-1.5">
            <Label htmlFor={codeId}>Code shown on a TV</Label>
            <Input
              id={codeId}
              required
              placeholder="For example ABCD-2345"
              autoComplete="off"
              autoCapitalize="characters"
              autoFocus={linked !== ''}
              value={code}
              onChange={(e) => setCode(e.target.value)}
            />
          </div>
          <Button type="submit" disabled={confirm.isPending || code.replace(/[^a-z0-9]/gi, '').length !== 8}>
            {confirm.isPending && <Loader2Icon className="animate-spin" />} Sign in the TV
          </Button>
          {linked !== '' && code !== '' && (
            <p className="text-sm text-muted-foreground sm:col-span-2">
              Only go on when this code is on your own TV now. Whoever shows it will be signed in as you.
            </p>
          )}
        </form>
        {list.length === 0 ? (
          <p className="text-sm text-muted-foreground">No app is signed in.</p>
        ) : (
          <ul className="divide-y divide-border/60">
            {list.map((d) => (
              <li key={d.id} className="flex items-center gap-3 py-3 text-sm">
                <MonitorSmartphoneIcon className="size-4 shrink-0 text-muted-foreground" />
                <div className="min-w-0 flex-1">
                  <p className="truncate font-medium">
                    {d.name}
                    {!d.mine && <span className="font-normal text-muted-foreground"> · {d.username}</span>}
                  </p>
                  <p className="text-xs text-muted-foreground">
                    Signed in {formatRelative(d.createdAt)}
                    {d.lastUsedAt ? ` · last used ${formatRelative(d.lastUsedAt)}` : ''}
                  </p>
                </div>
                <Button variant="outline" size="sm" disabled={revoke.isPending} onClick={() => revoke.mutate(d.id)}>
                  <XIcon /> Sign out
                </Button>
              </li>
            ))}
          </ul>
        )}
      </CardContent>
    </Card>
  )
}
