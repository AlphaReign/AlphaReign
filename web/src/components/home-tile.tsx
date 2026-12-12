import { PlayIcon } from 'lucide-react'
import { Link } from 'react-router-dom'

import { Poster } from '@/components/media'
import type { HomeTile } from '@/lib/api'

/** "S2 E5", or null for a film. */
export function episodeLabel(tile: Pick<HomeTile, 'seasonNumber' | 'episodeNumber'>): string | null {
  if (tile.seasonNumber === null || tile.episodeNumber === null) return null
  return `S${tile.seasonNumber} E${tile.episodeNumber}`
}

/** "1:02:05" or "4:10". */
export function clock(seconds: number): string {
  const s = Math.max(0, Math.floor(seconds))
  const h = Math.floor(s / 3600)
  const m = Math.floor((s % 3600) / 60)
  const rest = String(s % 60).padStart(2, '0')
  return h > 0 ? `${h}:${String(m).padStart(2, '0')}:${rest}` : `${m}:${rest}`
}

/** Why an item cannot be played yet, in words. */
export function notHereYet(tile: Pick<HomeTile, 'state' | 'airDate'>): string | null {
  switch (tile.state) {
    case 'upcoming':
      return tile.airDate ? `Airs ${new Date(`${tile.airDate}T12:00:00`).toLocaleDateString(undefined, { month: 'short', day: 'numeric' })}` : 'Not aired yet'
    case 'downloading':
      return 'Downloading'
    case 'wanted':
      return 'Not downloaded yet'
    case 'unavailable':
      return 'Not available'
    case 'not_on_disk':
      return 'Not downloaded'
    default:
      return null
  }
}

/** The address that plays a tile's item (from where the person stopped), or opens its title. */
export function tileLink(tile: HomeTile): string {
  if (tile.playable && tile.itemId !== null) {
    const label = episodeLabel(tile)
    const name = label ? `${tile.titleName} · ${label}${tile.itemName ? ` · ${tile.itemName}` : ''}` : tile.titleName
    const from = tile.position > 0 ? `t=${Math.floor(tile.position)}&` : ''
    return `/watch/${tile.itemId}?${from}name=${encodeURIComponent(name)}`
  }
  return `/titles/${tile.titleId}`
}

export function HomeTileCard({ tile }: { tile: HomeTile }) {
  const label = episodeLabel(tile)
  const waiting = notHereYet(tile)
  const second = label ? `${label}${tile.itemName ? ` · ${tile.itemName}` : ''}` : (tile.note ?? (tile.year ? String(tile.year) : null))
  const plays = tile.playable && tile.itemId !== null
  return (
    <li className="w-36 shrink-0">
      <Link to={tileLink(tile)} className="group block" aria-label={plays ? `Play ${tile.titleName}${label ? ` ${label}` : ''}` : tile.titleName}>
        <div className="relative">
          <Poster path={tile.posterPath} name={tile.titleName} className={waiting ? 'opacity-60' : undefined} />
          {plays && (
            <span className="absolute inset-0 flex items-center justify-center rounded-xl bg-black/40 opacity-0 transition group-hover:opacity-100">
              <PlayIcon className="size-10 text-white" />
            </span>
          )}
          {waiting && (
            <span className="absolute inset-x-2 top-2 rounded-md bg-black/75 px-2 py-1 text-center text-[11px] font-medium text-white">{waiting}</span>
          )}
          {tile.progress !== null && tile.progress > 0 && (
            <span className="absolute inset-x-2 bottom-2 h-1 overflow-hidden rounded-full bg-black/50">
              <span className="block h-full bg-primary" style={{ width: `${Math.round(tile.progress * 100)}%` }} />
            </span>
          )}
        </div>
        <p className="mt-2 truncate text-sm font-medium">{tile.titleName}</p>
        {second && <p className="truncate text-xs text-muted-foreground">{second}</p>}
        {label && tile.note && <p className="truncate text-xs text-muted-foreground">{tile.note}</p>}
      </Link>
    </li>
  )
}

export function HomeTileRow({ heading, tiles }: { heading: string; tiles: HomeTile[] }) {
  if (tiles.length === 0) return null
  return (
    <section className="mb-8">
      <h2 className="mb-3 text-lg font-semibold">{heading}</h2>
      <ul className="flex gap-4 overflow-x-auto pb-2">
        {tiles.map((tile) => (
          <HomeTileCard key={`${tile.titleId}-${tile.itemId ?? 0}`} tile={tile} />
        ))}
      </ul>
    </section>
  )
}
