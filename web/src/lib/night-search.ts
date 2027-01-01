import type { KeptFile, Night, NightItem } from '@/lib/api'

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
    case 'refused':
      return { label: 'Not taken', text: [item.release, item.detail].filter(Boolean).join(': ') }
    case 'nothing':
      return { label: item.why === 'missing' ? 'Still missing' : 'Nothing better', text: item.detail ?? '' }
    case 'skipped':
      return { label: 'Left out', text: item.detail ?? '' }
    default:
      return over || item.state === 'not_reached' ? { label: 'Not reached', text: 'It goes first the next night.' } : { label: 'Waiting', text: '' }
  }
}

/** The rows to show. Files that only wait for a better quality can be many hundred: the sentence above counts them until they are looked for. */
export const shownItems = (items: NightItem[]) =>
  items.filter((item) => item.why === 'missing' || item.why === 'dub' || (item.state !== 'planned' && item.state !== 'not_reached'))

/** The old files that can be put back, by title, in the order they came; the episodes of each in their own order. */
export function byTitle(files: KeptFile[]): { titleId: number; titleName: string; files: KeptFile[] }[] {
  const titles = new Map<number, { titleId: number; titleName: string; files: KeptFile[] }>()
  for (const file of files) {
    const title = titles.get(file.titleId) ?? { titleId: file.titleId, titleName: file.titleName, files: [] }
    title.files.push(file)
    titles.set(file.titleId, title)
  }
  const place = (file: KeptFile) => (file.season ?? 0) * 100_000 + (file.episode ?? 0)
  for (const title of titles.values()) title.files.sort((a, b) => place(a) - place(b))
  return [...titles.values()]
}

/** What putting back did, in one or two sentences. */
export function putBackText({ putBack, failed, undone }: { putBack: number; failed: { why: string }[]; undone: boolean }): string {
  if (undone) return 'The newer file is back, and the search goes on.'
  const done = putBack === 1 ? 'The old file is back.' : `${putBack} old files are back.`
  return failed.length > 0 ? `${done} ${failed.length} could not be put back: ${failed[0].why}` : `${done} Nothing better is looked for.`
}

/** How a night went, in one sentence. */
export function nightSummary(night: Night): string {
  if (night.planned === 0) return 'Nothing was missing, and no file waited for something better.'
  const counts = `${night.looked} of ${night.planned} looked for, ${night.found} found.`
  const left = night.notReached
  const notReached = left === 1 ? '1 was not reached and is next in line.' : `${left} were not reached and are next in line.`
  switch (night.ended) {
    case null:
      return `${counts} It goes on.`
    case 'time':
      return `${counts} It ended after six hours: ${notReached}`
    case 'limits':
      return `${counts} It ended because the indexers reached their limit for a night: ${notReached}`
    case 'indexers':
      return `${counts} It ended because no indexer could be asked: ${notReached}`
    default:
      return counts
  }
}
