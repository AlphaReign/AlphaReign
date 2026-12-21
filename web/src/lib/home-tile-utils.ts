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

/** The address that plays a tile's item (using the server's live resume point unless `fromStart`), or opens its title. */
export function tileLink(tile: HomeTile, fromStart = false): string {
  if (tile.playable && tile.itemId !== null) {
    const label = episodeLabel(tile)
    const name = label ? `${tile.titleName} · ${label}${tile.itemName ? ` · ${tile.itemName}` : ''}` : tile.titleName
    const prefix = fromStart ? 'from=start&' : ''
    return `/watch/${tile.itemId}?${prefix}name=${encodeURIComponent(name)}`
  }
  return `/titles/${tile.titleId}`
}

/** The title's page; for an episode, the series page with its season open and the episode in view. */
export function titlePage(tile: HomeTile): string {
  return tile.itemId !== null && tile.episodeNumber !== null ? `/titles/${tile.titleId}?episode=${tile.itemId}` : `/titles/${tile.titleId}`
}
