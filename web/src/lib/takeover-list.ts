import type { ListCopies, ListSum, ListSummary, ListWhat, OldFolder, RuleSide } from './api.ts'
import { formatBytes } from './format.ts'

/** What can become of a file, what it is called, and what that means. What loses something stands first. */
export const WHATS: { what: ListWhat; name: string; one: string; many: string; means: string }[] = [
  {
    what: 'deleted',
    name: 'Deleted',
    one: 'is deleted later',
    many: 'are deleted later',
    means:
      'Because just-in-time was chosen for a library, or the disk is full. Not at once, but after its title was taken over and the delay after watching is over.',
  },
  {
    what: 'moved',
    name: 'Moved',
    one: 'goes to another folder',
    many: 'go to another folder',
    means: 'The folder of its title gets another name, or goes into another library. Nothing is written over.',
  },
  {
    what: 'renamed',
    name: 'Renamed',
    one: 'gets another name',
    many: 'get another name',
    means: 'The folder stays, the file inside it is named as AlphaReign names files.',
  },
  {
    what: 'converted',
    name: 'Converted',
    one: 'is converted',
    many: 'are converted',
    means: 'Its library asks for another format. The original is kept until the takeover is done, and 30 days more.',
  },
  {
    what: 'better',
    name: 'Looked for better',
    one: 'is looked for in better quality',
    many: 'are looked for in better quality',
    means: 'It stays until a better one is here and was checked. What will be found nobody can say before.',
  },
  {
    what: 'fetched',
    name: 'Fetched',
    one: 'is missing and is fetched',
    many: 'are missing and are fetched',
    means: 'The old app waits for it, or somebody asked for it.',
  },
  { what: 'stays', name: 'Stay as they are', one: 'stays as it is', many: 'stay as they are', means: 'Nothing is done with it.' },
]

export const nameOf = (what: ListWhat) => WHATS.find((one) => one.what === what)?.name ?? what

const count = (many: number, one: string) => `${many.toLocaleString()} ${many === 1 ? one : `${one}s`}`

/** What is different about this list, in one sentence each. What does not happen is only said of deleting. */
export function inShort(summary: Pick<ListSummary, 'counts' | 'onlyLooking'>): { what: ListWhat; text: string; means: string; sum: ListSum }[] {
  return WHATS.flatMap(({ what, one, many, means }) => {
    const sum = summary.counts[what] ?? { files: 0, bytes: 0 }
    if (sum.files === 0) return what === 'deleted' ? [{ what, text: 'Nothing is deleted', means: '', sum }] : []
    // Every day, files that are there are renamed only by hand.
    const byHand = summary.onlyLooking && (what === 'moved' || what === 'renamed')
    const text = `${count(sum.files, 'file')} ${byHand ? 'would ' + (what === 'moved' ? 'go to another folder' : 'get another name') : sum.files === 1 ? one : many}`
    return [{ what, text, means: byHand ? 'Only when somebody asks for it in the library. It does not happen by itself.' : means, sum }]
  })
}

/** How much more or less room it takes in the end, as far as anybody can tell. */
export function roomText(summary: Pick<ListSummary, 'counts' | 'fetchedBytes' | 'betterBytes'>): string {
  const gone = summary.counts.deleted?.bytes ?? 0
  const looked = (summary.counts.better?.files ?? 0) + (summary.counts.fetched?.files ?? 0)
  const less = gone > 0 ? `${formatBytes(gone)} less by what is deleted. ` : ''
  if (looked === 0) return less || 'It takes no more room than now.'
  const parts = [
    (summary.counts.fetched?.files ?? 0) > 0 ? { bytes: summary.fetchedBytes, text: 'what is missing' } : null,
    (summary.counts.better?.files ?? 0) > 0 ? { bytes: summary.betterBytes, text: 'better files' } : null,
  ].filter((part) => part !== null)
  const said = parts
    .map(({ bytes, text }) => (bytes === null ? `for ${text} nobody can say how much` : `about ${formatBytes(bytes)} more for ${text}`))
    .join(', ')
  return `${less}${said.charAt(0).toUpperCase()}${said.slice(1)}. That is a guess by the size of the files you have, if all of it is found.`
}

/** "about 1 year and 3 months" for a number of nights that nobody counts. */
export function longTime(days: number): string {
  if (days < 60) return ''
  const months = Math.round(days / 30.4)
  if (months < 12) return `about ${months} months`
  const years = Math.floor(months / 12)
  const rest = months % 12
  return `about ${count(years, 'year')}${rest > 0 ? ` and ${count(rest, 'month')}` : ''}`
}

/** How long looking for the better files takes at the limits of the search at night. */
export function searchText(search: ListSummary['search']): string | null {
  if (search.files === 0) return null
  const files = count(search.files, 'file')
  if (search.nights === null) return `${files} to look for, but no indexer can be asked. As long as that is so, nothing better is found.`
  const nights = search.atNight ? count(search.nights, 'night') : count(search.nights, 'day')
  const long = longTime(search.nights)
  const limits = search.atNight
    ? `at most ${count(search.mostFiles, 'better file')} a night, and ${count(search.mostCalls, 'question')} to each indexer`
    : `about ${count(search.mostFiles, 'file')} a day, as the search at night is off`
  return `Looking for ${files} takes ${nights} or more${long && `, ${long}`}: ${limits}. You can change that under Downloads.`
}

/** What is sent to make the list again: what was chosen for the list that is shown, and what was changed since. */
export function choicesToSend(before: Record<string, RuleSide>, changed: Record<string, RuleSide>): Record<string, RuleSide> {
  return { ...before, ...changed }
}

/** The rules whose choice is another one than the list was made with. */
export function changedRules(rules: ListSummary['rules'], picked: Record<string, RuleSide>): string[] {
  return rules.filter((rule) => rule.chosen !== null && picked[rule.key] !== undefined && picked[rule.key] !== rule.chosen).map((rule) => rule.key)
}

/** The old folders for which another library is picked than the list was made with. */
export function changedFolders(folders: OldFolder[], picked: Record<string, number | null>): OldFolder[] {
  return folders.filter((folder) => picked[folder.libraryId] !== undefined && picked[folder.libraryId] !== folder.into)
}

/** How the files of an old folder get into their library, in a sentence. */
export function howText(folder: OldFolder): string {
  if (folder.into === null) return 'Its files stay where they are, in a library of their own.'
  const into = folder.choices.find((library) => library.id === folder.into)?.name ?? 'the other library'
  const stay =
    folder.stay > 0 ? ` ${count(folder.stay, 'title')} ${folder.stay === 1 ? 'stays' : 'stay'} in the old folder all the same. The list below says why.` : ''
  if (folder.how === 'refused') return `Its files cannot go into ${into}. ${folder.why ?? ''} Make that possible, or let them stay, and make the list again.`
  const how =
    folder.how === 'copied'
      ? 'copied: each is written once more and compared, and then the old one goes'
      : 'only renamed, as they are on the same disk. That is done at once and takes no room'
  return `Its files go into ${into}. They are ${how}.${stay}${folder.stay === 0 ? ' When nothing is left in the old folder, it goes, and its library too.' : ''}`
}

/** What the copies need on one disk, and whether it is there. */
export function copiesText(copies: ListCopies): string {
  const needs = `${count(copies.files, 'file')} (${formatBytes(copies.bytes)}) ${copies.files === 1 ? 'is' : 'are'} copied for ${copies.libraries.join(', ')}. That needs ${formatBytes(copies.needs)} at most at one time`
  if (copies.free === null) return `${needs}. How much is free cannot be measured.`
  const free = `${formatBytes(copies.free)} ${copies.free === 1 ? 'is' : 'are'} free beside what is to stay free`
  return copies.fits ? `${needs}, and ${free}.` : `${needs}, and only ${free}. Go is refused as long as that is so.`
}

/** What choosing just-in-time deletes, said before it is chosen. */
export function deletesText(deletes: [number, number]): string {
  const [files, bytes] = deletes
  const now =
    files > 0
      ? `With ours ${count(files, 'file')} (${formatBytes(bytes)}) would be deleted, as everybody who asked for ${files === 1 ? 'it' : 'them'} has watched ${files === 1 ? 'it' : 'them'}: not at once, but when the delay after watching is over. Later`
      : 'With ours nothing would be deleted now. Later'
  return `${now} each other one goes that everybody who asked for it has watched.`
}
