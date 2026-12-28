import type { ConversionSettings, VersionActivity, VersionEstimate, VersionRow } from './api.ts'
import { formatBytes, formatDuration } from './format.ts'

const files = (n: number) => `${n} ${n === 1 ? 'file' : 'files'}`

/** A profile in one line: "1080p · HEVC, or the original picture up to 10 Mb/s · quality 21". */
export function settingsWords(s: ConversionSettings): string {
  const size = s.maxHeight === 0 ? 'Picture size as it is' : s.maxHeight === 2160 ? 'Up to 4K' : `Up to ${s.maxHeight}p`
  const copy = s.copyPicture ? ` the original picture is kept when it fits${s.maxMbps ? ` (up to ${s.maxMbps} Mb/s)` : ''}` : ' always converted'
  return [`${size},${copy}`, `quality ${s.quality}`, ...(s.onlySmaller ? ['only when much smaller'] : [])].join(' · ')
}

/** What “Convert existing files” would do, line by line, before anything starts. */
export function estimateWords(e: VersionEstimate): string[] {
  if (e.files === 0) return ['Every file has its version already, or waits for it.']
  const lines: string[] = []
  if (e.make > 0) {
    const free = e.freeBytes === null ? '' : ` (${formatBytes(e.freeBytes)} are free)`
    lines.push(`${files(e.make)} to convert: about ${formatDuration(e.seconds)} of work while nobody watches, and ${formatBytes(e.bytes)} of space${free}.`)
  }
  if (e.sampleOnly > 0) lines.push(`${files(e.sampleOnly)} would hardly become smaller: a short test decides, and they are probably left alone.`)
  if (e.native > 0) lines.push(`${files(e.native)} already ${e.native === 1 ? 'plays' : 'play'} on every device and ${e.native === 1 ? 'is' : 'are'} left alone.`)
  if (e.unread > 0) lines.push(`${files(e.unread)} ${e.unread === 1 ? 'was' : 'were'} not read yet and ${e.unread === 1 ? 'is' : 'are'} not in these numbers.`)
  return lines
}

export function versionTitle(row: VersionRow): string {
  const name = row.titleName ?? 'A film that is gone'
  return row.seasonNumber != null && row.episodeNumber != null ? `${name} · S${row.seasonNumber} E${row.episodeNumber}` : name
}

/** "1080p · 1.2 GB of 8.4 GB · picture without loss" */
export function versionFacts(row: VersionRow): string {
  const size = row.sizeBytes === null ? null : row.sourceBytes === null ? formatBytes(row.sizeBytes) : `${formatBytes(row.sizeBytes)}, the original has ${formatBytes(row.sourceBytes)}`
  return [row.height ? `${row.height} lines` : null, size, row.copied ? 'picture without loss' : null].filter(Boolean).join(' · ')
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
    case 'space':
      return 'There is too little free space for the next one. It goes on when there is more.'
    default:
      return null
  }
}
