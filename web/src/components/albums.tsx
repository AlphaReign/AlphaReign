import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { toast } from 'sonner'
import { DiscIcon, PlusIcon, Loader2Icon } from 'lucide-react'
import { useState } from 'react'
import { StateBadge } from '@/components/media'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { useRequestTitle } from '@/hooks/use-request'
import { Switch } from '@/components/ui/switch'
import { api, type Item } from '@/lib/api'

/** The front cover of an album from the Cover Art Archive, or a plain tile when it has none. */
function AlbumCover({ album }: { album: Item }) {
  const [missing, setMissing] = useState(false)
  if (!album.externalId || missing) {
    return (
      <span className="flex size-12 shrink-0 items-center justify-center rounded-md bg-muted text-muted-foreground" aria-hidden>
        <DiscIcon className="size-5" />
      </span>
    )
  }
  return (
    <img
      src={`https://coverartarchive.org/release-group/${album.externalId}/front-250`}
      alt=""
      loading="lazy"
      className="size-12 shrink-0 rounded-md bg-muted object-cover"
      onError={() => setMissing(true)}
    />
  )
}

/** The albums of an artist, oldest first. Each is asked for by itself, or all that are missing at once. */
export function Albums({ titleId, items }: { titleId: number; items: Item[] }) {
  const request = useRequestTitle()
  const queryClient = useQueryClient()
  const follow = useQuery({ queryKey: ['follow', titleId], queryFn: () => api.followState(titleId) })
  const setFollow = useMutation({
    mutationFn: (on: boolean) => api.setFollow(titleId, on),
    onSuccess: (data) => queryClient.setQueryData(['follow', titleId], data),
    onError: (error) => toast.error(error.message),
  })
  const albums = items.filter((item) => item.kind === 'album')
  const open = albums.filter((album) => ['not_on_disk', 'deleted', 'unavailable'].includes(album.state))
  return (
    <Card className="mt-10 bg-card/60 backdrop-blur">
      <CardHeader>
        <CardTitle>Albums</CardTitle>
        <CardDescription>Studio albums and EPs, from MusicBrainz. Music is always kept: nothing is deleted after listening.</CardDescription>
      </CardHeader>
      <CardContent>
        <label className="mb-4 flex items-start gap-3 text-sm">
          <Switch
            checked={follow.data?.following ?? false}
            disabled={follow.isPending || setFollow.isPending || (follow.data?.by !== null && !follow.data?.following)}
            onCheckedChange={(checked) => setFollow.mutate(checked)}
          />
          <span>
            Follow this artist
            <span className="block text-xs text-muted-foreground">
              {follow.data?.by && !follow.data.following
                ? `${follow.data.by} follows this artist: new albums are requested for them.`
                : 'An album that comes out from today on is requested for you by itself. AlphaReign looks once a week.'}
            </span>
          </span>
        </label>
        {albums.length === 0 && <p className="text-sm text-muted-foreground">MusicBrainz lists no albums for this artist.</p>}
        {open.length > 1 && (
          <Button variant="outline" className="mb-4" disabled={request.isPending} onClick={() => request.mutate({ titleId, itemIds: open.map((a) => a.id) })}>
            {request.isPending ? <Loader2Icon className="animate-spin" /> : <PlusIcon />} Request all {open.length} that are not here
          </Button>
        )}
        <ul className="divide-y divide-border/60">
          {albums.map((album) => (
            <li key={album.id} className="flex flex-wrap items-center gap-3 py-3 text-sm">
              <AlbumCover album={album} />
              <span className="w-12 shrink-0 text-muted-foreground tabular-nums">{album.airDate?.slice(0, 4) ?? ''}</span>
              <div className="min-w-0 flex-1">
                <p className="truncate font-medium">{album.name}</p>
                {album.stateDetail && <p className="truncate text-xs text-muted-foreground">{album.stateDetail}</p>}
              </div>
              <StateBadge state={album.state} />
              {['not_on_disk', 'deleted', 'unavailable'].includes(album.state) && (
                <Button size="sm" disabled={request.isPending} onClick={() => request.mutate({ titleId, itemIds: [album.id] })}>
                  <PlusIcon /> Request
                </Button>
              )}
            </li>
          ))}
        </ul>
      </CardContent>
    </Card>
  )
}
