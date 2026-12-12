import { useQuery } from '@tanstack/react-query'
import { PlayIcon, RotateCcwIcon } from 'lucide-react'
import { Link } from 'react-router-dom'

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
    <Button size={size} render={<Link to={tileLink(tile)} />} title={tile.itemName ?? undefined}>
      {play.action === 'again' ? <RotateCcwIcon /> : <PlayIcon />} {text}
    </Button>
  )
}

/** A film's Play button, which says where the person stopped. */
export function FilmPlayButton({ itemId, name }: { itemId: number; name: string }) {
  const { data } = useQuery({ queryKey: ['play-position', itemId], queryFn: () => api.playPosition(itemId) })
  const at = data?.position?.position ?? 0
  return (
    <Button render={<Link to={`/watch/${itemId}?${at > 0 ? `t=${Math.floor(at)}&` : ''}name=${encodeURIComponent(name)}`} />}>
      <PlayIcon /> {at > 0 ? `Continue from ${clock(at)}` : 'Play'}
    </Button>
  )
}
