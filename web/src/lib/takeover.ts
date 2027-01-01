import type { TakeoverCount, TakeoverPart, TakeoverRun } from '@/lib/api'

export const PARTS: { part: TakeoverPart; name: string }[] = [
  { part: 'library', name: 'Libraries' },
  { part: 'title', name: 'Titles' },
  { part: 'file', name: 'Files' },
  { part: 'mark', name: 'Watch marks' },
]

/** Still at work, so the page asks again soon. */
export const isGoing = (run?: Pick<TakeoverRun, 'state'> | null) => run?.state === 'previewing' || run?.state === 'importing'

/** Whether the import of this preview was begun, so the numbers say what was done. */
export const wasBegun = (run: Pick<TakeoverRun, 'state' | 'previewedAt'>) =>
  run.previewedAt !== null && (run.state === 'importing' || run.state === 'stopped' || run.state === 'done')

/** A reason as a sentence of its own. */
export const upperFirst = (text: string) => text.charAt(0).toUpperCase() + text.slice(1)

export interface Tally {
  /** To come in, and not done yet. */
  open: number
  done: number
  /** Was to come in, and could not. */
  failed: number
  here: number
  skipped: number
  /** Of the files that come in or came in. */
  bytes: number
}

export function tally(counts: TakeoverCount[]): Tally {
  const sum: Tally = { open: 0, done: 0, failed: 0, here: 0, skipped: 0, bytes: 0 }
  for (const count of counts) {
    if (count.plan === 'here') sum.here += count.lines
    else if (count.plan === 'skip') sum.skipped += count.lines
    else if (count.result === 'skipped') sum.failed += count.lines
    else {
      if (count.result === 'done') sum.done += count.lines
      else sum.open += count.lines
      sum.bytes += count.bytes
    }
  }
  return sum
}

/** What a part came to, in a few words: "12 come in, 3 here already, 1 left out". */
export function tallyText(sum: Tally, begun: boolean): string {
  const words: string[] = []
  const say = (number: number, text: string) => {
    if (number > 0) words.push(`${number.toLocaleString()} ${text}`)
  }
  say(sum.done, 'came in')
  say(sum.open, begun ? 'still to come' : sum.open === 1 ? 'comes in' : 'come in')
  say(sum.here, 'here already')
  say(sum.skipped, 'left out')
  say(sum.failed, 'could not be taken')
  return words.length > 0 ? words.join(', ') : 'none'
}

/** The libraries of the files, or the people of the marks, in the order of the alphabet. */
export function byShown(counts: TakeoverCount[]): { shown: string; sum: Tally }[] {
  const groups = new Map<string, TakeoverCount[]>()
  for (const count of counts) groups.set(count.shown, [...(groups.get(count.shown) ?? []), count])
  return [...groups.entries()].sort(([a], [b]) => a.localeCompare(b)).map(([shown, some]) => ({ shown, sum: tally(some) }))
}

/** Where an import stands, in a sentence or two. */
export function runText(run: TakeoverRun): string {
  const sum = tally(run.counts ?? [])
  switch (run.state) {
    case 'previewing':
      return 'Making the preview. Nothing is written but the plan.'
    case 'previewed':
      return sum.open === 0
        ? 'Nothing to bring in: everything these apps have is here already, or is left out for the reason given.'
        : 'This is the preview. Nothing is imported yet.'
    case 'importing':
      return `Importing: ${(sum.done + sum.failed).toLocaleString()} of ${(sum.done + sum.failed + sum.open).toLocaleString()} done.`
    case 'stopped':
      return `Stopped, with ${sum.open.toLocaleString()} of ${(sum.done + sum.failed + sum.open).toLocaleString()} still to do. What came in stays, and the import can go on.`
    case 'done':
      return sum.failed === 0
        ? 'Imported. What came in is left alone: the old apps look after it as before.'
        : `Imported, but ${sum.failed.toLocaleString()} could not be taken. What came in is left alone: the old apps look after it as before.`
    default:
      return 'There is no preview.'
  }
}
