import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { EyeIcon, EyeOffIcon, PlayIcon, RotateCcwIcon, XIcon } from 'lucide-react'
import { Link } from 'react-router-dom'
import { toast } from 'sonner'

import { clock, episodeLabel, notHereYet, tileLink } from '@/components/home-tile'
import { Button } from '@/components/ui/button'
import { api } from '@/lib/api'

/**
 * The Play button of a series (or of one season): "Continue S2 E4" where the person stopped, else
 * "Play S2 E5" after the furthest episode they watched, "Play S1 E1" when not started, "Play S1 E1
 * again" when all is watched. When that episode is not here yet the button says why and is off.
 */
export function SeriesPlayButton({ titleId, season, size }: { titleId: number; season?: number; size?: 'sm' | 'default' }) {
  const { data } = useQuery({ queryKey: ['title-play', titleId, season ?? null], queryFn: () => api.titlePlay(titleId, season) })
  const play = data?.play
  if (!play) return null
  const tile = play.tile
  const label = episodeLabel(tile) ?? ''
  const waiting = notHereYet(tile)
  if (!tile.playable || tile.itemId === null) {
    return (
      <Button size={size} variant="outline" disabled>
        <PlayIcon /> {label} · {waiting ?? 'Not here yet'}
      </Button>
    )
  }
  const text = play.action === 'continue' ? `Continue ${label} from ${clock(tile.position)}` : play.action === 'again' ? `Play ${label} again` : `Play ${label}`
  return (
    <>
      <Button size={size} render={<Link to={tileLink(tile)} />} title={tile.itemName ?? undefined}>
        {play.action === 'again' ? <RotateCcwIcon /> : <PlayIcon />} {text}
      </Button>
      {play.action === 'continue' && season === undefined && <ForgetButton itemId={tile.itemId} name={`${tile.titleName} ${label}`} size={size} />}
    </>
  )
}

/** Clear the resume point: the item leaves Continue watching and plays from the start. */
function ForgetButton({ itemId, name, size }: { itemId: number; name: string; size?: 'sm' | 'default' }) {
  const queryClient = useQueryClient()
  const forget = useMutation({
    mutationFn: () => api.clearPosition(itemId),
    onSuccess: () => {
      for (const queryKey of [['watch-home'], ['home'], ['title-play'], ['play-position']]) void queryClient.invalidateQueries({ queryKey })
      toast.success(`${name} is no longer in Continue watching`)
    },
    onError: (error) => toast.error(error.message),
  })
  return (
    <Button size={size} variant="ghost" disabled={forget.isPending} onClick={() => forget.mutate()}>
      <XIcon /> Remove from Continue watching
    </Button>
  )
}

/**
 * A film's Play button, which says where the person stopped, with Play from the start and Remove
 * from Continue watching beside it; and, where no other button does it, Mark watched / unwatched
 * for this person.
 */
export function FilmPlayButton({ itemId, titleId, name, markable }: { itemId: number; titleId: number; name: string; markable: boolean }) {
  const queryClient = useQueryClient()
  const { data } = useQuery({ queryKey: ['play-position', itemId], queryFn: () => api.playPosition(itemId) })
  const watchedQuery = useQuery({ queryKey: ['watched', titleId], queryFn: () => api.watchedItems(titleId), enabled: markable })
  const watched = watchedQuery.data?.itemIds.includes(itemId) ?? false
  const mark = useMutation({
    mutationFn: () => (watched ? api.markUnwatched(itemId) : api.markWatched(itemId)),
    onSuccess: () => {
      for (const queryKey of [['watched'], ['watch-home'], ['home'], ['play-position'], ['title']]) void queryClient.invalidateQueries({ queryKey })
      toast.success(watched ? `${name} is marked not watched` : `${name} is marked watched`)
    },
    onError: (error) => toast.error(error.message),
  })
  const at = data?.position?.position ?? 0
  const watch = (from: string) => `/watch/${itemId}?${from}name=${encodeURIComponent(name)}`
  return (
    <>
      <Button render={<Link to={watch(at > 0 ? `t=${Math.floor(at)}&` : '')} />}>
        <PlayIcon /> {at > 0 ? `Continue from ${clock(at)}` : 'Play'}
      </Button>
      {at > 0 && (
        <Button variant="outline" render={<Link to={watch('from=start&')} />}>
          <RotateCcwIcon /> Play from the start
        </Button>
      )}
      {at > 0 && <ForgetButton itemId={itemId} name={name} />}
      {markable && watchedQuery.data && (
        <Button variant="ghost" disabled={mark.isPending} onClick={() => mark.mutate()}>
          {watched ? <EyeOffIcon /> : <EyeIcon />} {watched ? 'Mark not watched' : 'Mark watched'}
        </Button>
      )}
    </>
  )
}
