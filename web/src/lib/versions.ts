import type { ConversionSettings, VersionActivity, VersionEstimate, VersionRow } from './api.ts'
import { formatBytes } from './format.ts'

const files = (n: number) => `${n} ${n === 1 ? 'file' : 'files'}`

/** A profile in one line: "1080p · HEVC, or the original picture up to 10 Mb/s · quality 21". */
export function settingsWords(s: ConversionSettings): string {
  const size = s.maxHeight === 0 ? 'Picture size as it is' : s.maxHeight === 2160 ? 'Up to 4K' : `Up to ${s.maxHeight}p`
  const copy = s.copyPicture ? ` the original picture is kept when it fits${s.maxMbps ? ` (up to ${s.maxMbps} Mb/s)` : ''}` : ' always converted'
  return [`${size},${copy}`, `quality ${s.quality}`, ...(s.sdr ? ['HDR becomes SDR'] : []), ...(s.onlySmaller ? ['only when much smaller'] : [])].join(' · ')
}

/** A number with two digits that count: 3, 14, 140. */
function round(n: number): number {
  const step = 10 ** Math.max(0, Math.floor(Math.log10(Math.max(n, 1))) - 1)
  return Math.round(n / step) * step
}

function fromTo(low: number, high: number, unit: string): string {
  const [a, b] = [round(low), round(high)]
  return a === b ? `about ${b} ${unit}` : `${a} to ${b} ${unit}`
}

/** "3 to 5 hours", from seconds. */
export function workRange(low: number, high: number): string {
  if (high < 90) return 'about a minute'
  if (high < 5400) return fromTo(Math.max(1, low / 60), high / 60, 'minutes')
  return low < 3600 ? `${round(low / 60)} minutes to ${round(high / 3600)} hours` : fromTo(low / 3600, high / 3600, 'hours')
}

/** "20 to 30 GB", in the unit of the larger one. */
export function spaceRange(low: number, high: number): string {
  const units = ['B', 'KB', 'MB', 'GB', 'TB', 'PB']
  const unit = Math.min(units.length - 1, Math.floor(Math.log2(Math.max(high, 1)) / 10))
  const size = 1024 ** unit
  // Below ten one place more: 1.2 to 1.8 TB.
  return high / size < 10 && unit > 0
    ? low / size < 0.05
      ? `up to ${(high / size).toFixed(1)} ${units[unit]}`
      : `${(low / size).toFixed(1)} to ${(high / size).toFixed(1)} ${units[unit]}`
    : fromTo(low / size, high / size, units[unit])
}

/** False until the first file was tried: a guess would be far off for some films, so none is shown. */
export function known(e: VersionEstimate): boolean {
  return e.testing === null || e.tested + e.made > 0
}

/** Where the numbers come from, so that nobody takes a guess for more. */
export function sourceWords(e: VersionEstimate): string {
  if (e.testing) {
    const wait = e.waitsFor === 'playback' ? ' It goes on when nobody watches.' : e.waitsFor === 'download' ? ' A download for a device goes first.' : ''
    const some = e.testing.of > 0 ? `Trying short pieces of ${files(e.testing.of)} (${e.testing.done} done): ${known(e) ? 'the numbers become more exact' : 'hours and space come with the first'}.` : 'Choosing a few files to try.'
    return some + wait
  }
  if (e.made > 0) return `Reckoned from the ${files(e.made)} made so far${e.tested > 0 ? ` and short tests of ${e.tested} more` : ''}.`
  if (e.tested > 0) return `Reckoned from short tests of ${files(e.tested)}. After the first five it is corrected.`
  return 'A rough guess: nothing was tried yet.'
}

/** Work and space in one sentence. */
export function rangeWords(e: VersionEstimate): string {
  const free = e.freeBytes === null ? '' : ` (${formatBytes(e.freeBytes)} are free)`
  return `${workRange(e.secondsLow, e.secondsHigh)} of work while nobody watches, and ${spaceRange(e.bytesLow, e.bytesHigh)} of space${free}`
}

/** What converting files would do, line by line, before anything starts. */
export function estimateWords(e: VersionEstimate): string[] {
  if (e.files === 0) return ['Every file has its version already, or waits for it.']
  const lines: string[] = []
  if (e.make > 0) lines.push(`${files(e.make)} to convert${known(e) ? `: ${rangeWords(e)}` : ''}.`)
  if (e.make > 0 && e.replacesBytes > 0) lines.push(`The versions they replace take ${formatBytes(e.replacesBytes)} now. Each stays in use until its new one is ready.`)
  if (e.sampleOnly > 0) lines.push(`${files(e.sampleOnly)} would hardly become smaller: a short test decides, and they are probably left alone.`)
  if (e.native > 0) lines.push(`${files(e.native)} already ${e.native === 1 ? 'plays' : 'play'} on every device and ${e.native === 1 ? 'is' : 'are'} left alone.`)
  if (e.unread > 0) lines.push(`${files(e.unread)} ${e.unread === 1 ? 'was' : 'were'} not read yet and ${e.unread === 1 ? 'is' : 'are'} not in these numbers.`)
  return lines
}

/** "1080p": by the width too, as a wide film of 1920 columns has only 800 lines. */
export function sizeName(width: number | null, height: number | null): string | null {
  if (!height) return null
  const lines = Math.max(height, ((width ?? 0) * 9) / 16)
  const names: [number, string][] = [[2160, '4K'], [1440, '1440p'], [1080, '1080p'], [720, '720p'], [576, '576p'], [480, '480p']]
  return names.find(([least]) => lines >= least * 0.95)?.[1] ?? `${height}p`
}

export function versionTitle(row: VersionRow): string {
  const name = row.titleName ?? 'A movie that is gone'
  return row.seasonNumber != null && row.episodeNumber != null ? `${name} · S${row.seasonNumber} E${row.episodeNumber}` : name
}

/** "1080p · 1.2 GB of 8.4 GB · picture without loss" */
export function versionFacts(row: VersionRow): string {
  const size = row.sizeBytes === null ? null : row.sourceBytes === null ? formatBytes(row.sizeBytes) : `${formatBytes(row.sizeBytes)}, the original has ${formatBytes(row.sourceBytes)}`
  return [sizeName(row.width, row.height), size, row.copied ? 'picture without loss' : null].filter(Boolean).join(' · ')
}

const STEPS = { sample: 'Trying a few pieces of', convert: 'Converting', check: 'Checking' }

export function stepWords(step: keyof typeof STEPS): string {
  return STEPS[step]
}

/** Why nothing is made now, or null when it goes on. */
export function waitWords(waitsFor: VersionActivity['waitsFor']): string | null {
  switch (waitsFor) {
    case 'paused':
      return 'Paused.'
    case 'playback':
      return 'Somebody is watching. It goes on when nobody does.'
    case 'download':
      return 'A download for a device is prepared first.'
    case 'night':
      return 'The short work of the night comes first: openings, and pictures for the bar.'
    case 'space':
      return 'There is too little free space for the next one. It goes on when there is more.'
    default:
      return null
  }
}
