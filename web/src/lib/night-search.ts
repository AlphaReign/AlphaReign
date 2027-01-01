import type { KeptFile, Night, NightItem } from '@/lib/api'

const WHY: Record<NightItem['why'], string> = {
  missing: 'Missing',
  reported: 'Reported',
  dub: 'No dub',
  codec: 'Dub in AV1',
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
      return { label: 'Here', text: [item.release, item.detail].filter(Boolean).join(': ') }
    case 'coming':
      return { label: 'Coming', text: [item.release, item.detail].filter(Boolean).join(': ') }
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

/** What failed for it before, one line each: what came instead is in the text of its outcome. */
export const failedLines = (item: Pick<NightItem, 'failed'>) =>
  item.failed.map(({ release, why }) => `Failed: ${release}${why ? `: ${why}` : ''}`)

/** The rows to show. Files that only wait for a better quality can be many hundred: the sentence above counts them until they are looked for. */
export const shownItems = (items: NightItem[]) =>
  items.filter((item) => item.failed.length > 0 || item.why === 'missing' || item.why === 'reported' || item.why === 'dub' || (item.state !== 'planned' && item.state !== 'not_reached'))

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

/** Why a night had places for fewer better files than the setting says. Nothing when it had them all. */
function placesText({ most, mostWhy }: Pick<Night, 'most' | 'mostWhy'>): string {
  if (most === null || (mostWhy !== 'room' && mostWhy !== 'time')) return ''
  const files = most === 1 ? '1 better file' : `${most} better files`
  return mostWhy === 'room' ? ` The free room on the disk was enough for ${files}.` : ` Its hours were enough for ${files}.`
}

/** How a night went, in one sentence. */
export function nightSummary(night: Night): string {
  if (night.planned === 0) return 'Nothing was missing, and no file waited for something better.'
  const failed = night.failed === 0 ? '' : night.failed === 1 ? ' 1 download failed.' : ` ${night.failed} downloads failed.`
  const counts = `${night.looked} of ${night.planned} looked for, ${night.found} found.${failed}${placesText(night)}`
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
