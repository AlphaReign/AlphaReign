import type { Night, NightItem } from '@/lib/api'

const WHY: Record<NightItem['why'], string> = {
  missing: 'Missing',
  dub: 'No dub',
  words: 'Nothing preferred',
  quality: 'Better quality',
  group: 'Other release group',
}

/** Why a night looked for something, in two or three words. */
export const whyLabel = (why: NightItem['why']) => WHY[why] ?? why

/** "S01E02 · A name", or what it is. */
export function nightItemLabel(item: Pick<NightItem, 'kind' | 'season' | 'episode' | 'name'>): string {
  if (item.kind === 'episode' && item.season !== null && item.episode !== null) {
    const number = `S${String(item.season).padStart(2, '0')}E${String(item.episode).padStart(2, '0')}`
    return item.name ? `${number} · ${item.name}` : number
  }
  return item.kind === 'album' ? (item.name ?? 'Album') : 'Movie'
}

/** What became of one thing a night looked for. `over`: the night is over, so what is still planned was not reached. */
export function outcome(item: NightItem, over: boolean): { label: string; text: string } {
  switch (item.state) {
    case 'here':
      return { label: 'Here', text: item.release ?? '' }
    case 'coming':
      return { label: 'Coming', text: item.release ?? '' }
    case 'waits':
      return { label: 'Waits for Go', text: item.release ?? '' }
    case 'refused':
      return { label: 'Not taken', text: [item.release, item.detail].filter(Boolean).join(': ') }
    case 'nothing':
      return { label: item.why === 'missing' ? 'Still missing' : 'Nothing better', text: item.detail ?? '' }
    case 'skipped':
      return { label: 'Left out', text: item.detail ?? '' }
    default:
      return over ? { label: 'Not reached', text: 'It goes first the next night.' } : { label: 'Waiting', text: '' }
  }
}

/** What waits for "Go", by title, in the order it came. */
export function byTitle(items: NightItem[]): { titleId: number; titleName: string; items: NightItem[] }[] {
  const titles = new Map<number, { titleId: number; titleName: string; items: NightItem[] }>()
  for (const item of items) {
    const title = titles.get(item.titleId) ?? { titleId: item.titleId, titleName: item.titleName, items: [] }
    title.items.push(item)
    titles.set(item.titleId, title)
  }
  return [...titles.values()]
}

/** What "Go" began, in one sentence. */
export function goneText({ started, later }: { started: number; later: number }): string {
  if (started + later === 0) return 'The night search goes ahead by itself now.'
  const now = `${started} ${started === 1 ? 'file is' : 'files are'} on the way.`
  return later > 0 ? `${now} ${later} more ${later === 1 ? 'comes' : 'come'} in the nights after.` : now
}

/** How a night went, in one sentence. */
export function nightSummary(night: Night): string {
  if (night.planned === 0) return 'Nothing was missing, and no file waited for something better.'
  const waits = night.waits > 0 ? ` ${night.waits} better ${night.waits === 1 ? 'file waits' : 'files wait'} for Go.` : ''
  const counts = `${night.looked} of ${night.planned} looked for, ${night.found} found.${waits}`
  switch (night.ended) {
    case null:
      return `${counts} It goes on.`
    case 'time':
      return `${counts} Six hours were over; the rest goes first the next night.`
    case 'limits':
      return `${counts} The indexers' searches for a night were used up; the rest goes first the next night.`
    case 'indexers':
      return `${counts} No indexer could be asked.`
    default:
      return counts
  }
}
