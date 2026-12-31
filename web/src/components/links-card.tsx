import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { ExternalLinkIcon, LinkIcon, Loader2Icon, UnlinkIcon } from 'lucide-react'
import { useEffect, useId, useRef, useState } from 'react'
import { toast } from 'sonner'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { api } from '@/lib/api'

type Server = Awaited<ReturnType<typeof api.myLinks>>['servers'][number]

function JellyfinLink({ server, onDone }: { server: Server; onDone: () => void }) {
  const [username, setUsername] = useState('')
  const [password, setPassword] = useState('')
  const ids = { username: useId(), password: useId() }
  const link = useMutation({
    mutationFn: () => api.linkJellyfin(server.id, username, password),
    onSuccess: () => {
      toast.success(`Linked your account on ${server.name}`)
      onDone()
    },
    onError: (error) => toast.error(error.message),
  })
  return (
    <form
      className="grid gap-3 rounded-xl border border-dashed border-border/70 p-4 sm:grid-cols-[1fr_1fr_auto] sm:items-end"
      onSubmit={(event) => {
        event.preventDefault()
        link.mutate()
      }}
    >
      <div className="grid gap-1.5">
        <Label htmlFor={ids.username}>Your Jellyfin user name</Label>
        <Input id={ids.username} required autoComplete="off" value={username} onChange={(e) => setUsername(e.target.value)} />
      </div>
      <div className="grid gap-1.5">
        <Label htmlFor={ids.password}>Your Jellyfin password</Label>
        <Input id={ids.password} type="password" autoComplete="off" value={password} onChange={(e) => setPassword(e.target.value)} />
      </div>
      <Button type="submit" disabled={link.isPending}>
        {link.isPending && <Loader2Icon className="animate-spin" />} Link
      </Button>
    </form>
  )
}

function PlexLink({ server, onDone }: { server: Server; onDone: () => void }) {
  const [ticket, setTicket] = useState<string | null>(null)
  const onDoneRef = useRef(onDone)
  useEffect(() => {
    onDoneRef.current = onDone
  }, [onDone])
  const start = useMutation({
    mutationFn: api.plexSignInStart,
    onSuccess: ({ signIn }) => {
      setTicket(signIn.ticket)
      window.open(signIn.authUrl, '_blank', 'noopener')
    },
    onError: (error) => toast.error(error.message),
  })
  useEffect(() => {
    if (!ticket) return
    let stopped = false
    const timer = setInterval(async () => {
      try {
        if ((await api.linkPlex(ticket)).approved && !stopped) {
          clearInterval(timer)
          setTicket(null)
          toast.success(`Linked your Plex account on ${server.name}`)
          onDoneRef.current()
        }
      } catch (e) {
        clearInterval(timer)
        if (!stopped) {
          setTicket(null)
          toast.error(e instanceof Error ? e.message : 'The Plex account was not linked.')
        }
      }
    }, 2000)
    return () => {
      stopped = true
      clearInterval(timer)
    }
  }, [ticket, server.name])
  return (
    <Button variant="outline" size="sm" disabled={start.isPending || ticket !== null} onClick={() => start.mutate()}>
      {start.isPending || ticket ? <Loader2Icon className="animate-spin" /> : <ExternalLinkIcon />}
      {ticket ? 'Waiting for plex.tv…' : 'Link with Plex'}
    </Button>
  )
}

/** Your accounts on the media servers. With a link AlphaReign knows what you, and not someone else, watched. */
export function LinksCard() {
  const queryClient = useQueryClient()
  const links = useQuery({ queryKey: ['my-links'], queryFn: api.myLinks })
  const [open, setOpen] = useState<number | null>(null)
  const refresh = () => {
    setOpen(null)
    void queryClient.invalidateQueries({ queryKey: ['my-links'] })
    void queryClient.invalidateQueries({ queryKey: ['media-servers'] })
  }
  const unlink = useMutation({ mutationFn: api.unlinkServer, onSuccess: refresh, onError: (error) => toast.error(error.message) })
  const servers = links.data?.servers ?? []
  return (
    <Card className="bg-card/60 backdrop-blur">
      <CardHeader>
        <CardTitle>Your media server accounts</CardTitle>
        <CardDescription>
          AlphaReign reads what you have watched from these accounts. A file you asked for in a just-in-time library is removed after you watched it.
        </CardDescription>
      </CardHeader>
      <CardContent>
        {links.data && servers.length === 0 && <p className="text-sm text-muted-foreground">No media server is set up yet.</p>}
        <ul className="divide-y divide-border/60">
          {servers.map((server) => (
            <li key={server.id} className="grid gap-3 py-3">
              <div className="flex flex-wrap items-center justify-between gap-3">
                <p className="flex flex-wrap items-center gap-2 text-sm font-medium">
                  {server.name}
                  <Badge variant="outline">{server.kind === 'plex' ? 'Plex' : 'Jellyfin'}</Badge>
                  <span className="font-normal text-muted-foreground">{server.linkedAs ? `linked as ${server.linkedAs}` : 'not linked'}</span>
                </p>
                <div className="flex gap-2">
                  {server.linkedAs ? (
                    <Button variant="ghost" size="sm" disabled={unlink.isPending} onClick={() => unlink.mutate(server.id)}>
                      <UnlinkIcon /> Remove the link
                    </Button>
                  ) : server.kind === 'plex' ? (
                    <PlexLink server={server} onDone={refresh} />
                  ) : (
                    <Button variant="outline" size="sm" aria-expanded={open === server.id} onClick={() => setOpen(open === server.id ? null : server.id)}>
                      <LinkIcon /> Link with Jellyfin
                    </Button>
                  )}
                </div>
              </div>
              {open === server.id && !server.linkedAs && <JellyfinLink server={server} onDone={refresh} />}
            </li>
          ))}
        </ul>
      </CardContent>
    </Card>
  )
}
