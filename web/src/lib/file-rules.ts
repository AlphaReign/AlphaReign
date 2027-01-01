import type { FileCase, FileRule, FileRuleFound } from './api.ts'

type Choice = { value: string; label: string }

/** What a rule can be for. `choices`: one of these; `number`: a number, with its words around it. */
export const CONDITIONS: { condition: string; label: string; choices?: Choice[]; number?: { least: number; most: number; first: number; unit: string } }[] = [
  { condition: 'dolby_vision_5', label: 'Dolby Vision 5 (green and purple without Dolby Vision)' },
  {
    condition: 'hdr',
    label: 'HDR',
    choices: [
      { value: 'any', label: 'Every kind' },
      { value: 'hdr10', label: 'HDR10' },
      { value: 'hlg', label: 'HLG' },
      { value: 'dolby_vision', label: 'Dolby Vision, every kind' },
    ],
  },
  {
    condition: 'codec',
    label: 'The way the picture is stored',
    choices: [
      { value: 'av1', label: 'AV1' },
      { value: 'vp9', label: 'VP9' },
      { value: 'h264_10', label: 'H.264 with 10 bits' },
      { value: 'mpeg4', label: 'MPEG-4 (DivX, Xvid)' },
      { value: 'mpeg2', label: 'MPEG-2' },
      { value: 'vc1', label: 'VC-1' },
    ],
  },
  {
    condition: 'larger_than',
    label: 'A picture larger than',
    choices: [
      { value: '1080', label: '1080p' },
      { value: '720', label: '720p' },
    ],
  },
  {
    condition: 'smaller_than',
    label: 'A picture smaller than',
    choices: [
      { value: '2160', label: '4K' },
      { value: '1080', label: '1080p' },
      { value: '720', label: '720p' },
    ],
  },
  {
    condition: 'sound',
    label: 'Sound',
    choices: [
      { value: 'to_convert', label: 'Only DTS, TrueHD or others that must be converted' },
      { value: 'none', label: 'None at all' },
    ],
  },
  {
    condition: 'container',
    label: 'The kind of file',
    choices: [
      { value: 'avi', label: 'AVI' },
      { value: 'ts', label: 'TS' },
      { value: 'wmv', label: 'WMV' },
    ],
  },
  { condition: 'bigger_than', label: 'A file larger than', number: { least: 1, most: 500, first: 40, unit: 'GB' } },
  { condition: 'too_short', label: 'A movie that is too short', number: { least: 10, most: 95, first: 70, unit: '% of its length, or less' } },
]

/** Converting helps against it: not when picture or minutes are missing. */
export const convertingHelps = (condition: string) => condition !== 'too_short' && condition !== 'smaller_than'

/** The first choice of a condition. */
export function firstValue(condition: string): string {
  const c = CONDITIONS.find((one) => one.condition === condition)
  return c?.choices?.[0].value ?? (c?.number ? String(c.number.first) : '')
}

export function conditionWords(rule: Pick<FileRule, 'condition' | 'value'>): string {
  const c = CONDITIONS.find((one) => one.condition === rule.condition)
  if (!c) return rule.condition
  if (rule.condition === 'too_short') return `Shorter than ${rule.value}% of the length it should have`
  if (c.number) return `${c.label} ${rule.value} ${c.number.unit}`
  const choice = c.choices?.find((one) => one.value === rule.value)
  if (!choice) return c.label
  return rule.condition.endsWith('_than') ? `${c.label} ${choice.label}` : `${c.label}: ${choice.label}`
}

export const ACTIONS: Record<FileRule['action'], { label: string; help: string }> = {
  mark: { label: 'Only mark it', help: 'The file is listed here and at its title. Nothing else happens.' },
  convert: { label: 'Convert it', help: 'A version that plays everywhere is made beside it, while nobody watches. The file stays as it is.' },
  replace: {
    label: 'Look for another release',
    help: 'This release goes on the blocklist of the movie or episode. The file stays until another one is here that has at least its quality, its languages and its length, fits no such rule and was read to its end without an error. Then the old file is kept for 30 days more. One that is only some minutes shorter waits here for you to take it. At most three are downloaded for each file. For an episode, a season pack is taken when there is no release of the episode alone; the other episodes stay as they are.',
  },
}

const files = (n: number) => `${n} ${n === 1 ? 'file' : 'files'}`

/** What the button would do with the files that are there. */
export function startWords(rule: FileRule, found: FileRuleFound): string {
  const one = found.files === 1
  switch (rule.action) {
    case 'mark':
      return `${files(found.files)} will be marked. Nothing else happens to ${one ? 'it' : 'them'}.`
    case 'convert':
      return `A version of ${files(found.files)} will be made while nobody watches. It can take hours for each, and needs space beside the ${one ? 'original, which stays' : 'originals, which stay'}.`
    default:
      return `Another release of ${files(found.files)} will be looked for, two downloads at a time. ${one ? 'The file stays until its' : 'Each file stays until its'} new one is here and proven.${convertingHelps(rule.condition) ? ' After 7 days without one, a version that plays everywhere is made.' : ''}`
  }
}

export function leftWords(found: FileRuleFound): string | null {
  const parts = [
    found.leftAlone > 0 ? `${files(found.leftAlone)} you chose or keep ${found.leftAlone === 1 ? 'is' : 'are'} left alone` : '',
    found.unread > 0 ? `${files(found.unread)} ${found.unread === 1 ? 'was' : 'were'} not read yet` : '',
  ].filter(Boolean)
  return parts.length > 0 ? `${parts.join('; ')}.` : null
}

export const STATES: Record<FileCase['state'], string> = {
  marked: 'Marked',
  converting: 'Converting',
  searching: 'Looking for another',
  downloading: 'Another is coming',
  given_up: 'No other found',
  kept: 'Kept',
  solved: 'Replaced',
}

/** What a case is called now: a version that is ready ends the converting. */
export function stateWords(row: FileCase): string {
  if (row.check) return 'Being checked'
  if (row.state !== 'converting') return STATES[row.state]
  if (row.versionState === 'ready') return 'Version ready'
  return row.versionState === 'failed' || row.versionState === 'left' ? 'Not converted' : STATES.converting
}

/** How far the check of the new file is. */
export function checkWords(check: NonNullable<FileCase['check']>): string {
  const minutes = check.secondsLeft === null ? null : Math.max(1, Math.round(check.secondsLeft / 60))
  const left = minutes === null ? '' : minutes < 90 ? `, about ${minutes} ${minutes === 1 ? 'minute' : 'minutes'} left` : `, about ${Math.round(minutes / 60)} hours left`
  const waits = { playback: ' It waits while somebody watches.', download: ' It waits while a download is prepared.' }
  const how = check.onChip ? 'on the graphics chip' : 'on the processor'
  return `The new file is read to its end, to be sure that nothing in it is broken: ${Math.floor(check.progress * 100)} %${check.waitsFor ? '.' : `${left}, ${how}.`}${check.waitsFor ? waits[check.waitsFor] : ''}`
}

/** What can be taken by hand, and how long. */
function offerWords(offer: NonNullable<FileCase['offer']>): string {
  const days = Math.max(1, Math.round((offer.until - Date.now() / 1000) / 86_400))
  const rest = offer.whole ? '' : ' The rest of the pack is downloaded then.'
  return `A shorter one is here: ${offer.release}. ${offer.why} You can take it for ${days} more ${days === 1 ? 'day' : 'days'}.${rest}`
}

/** The button that takes it. It says so when more than this one file is replaced. */
export const takeWords = (offer: NonNullable<FileCase['offer']>) => (offer.episodes > 1 ? `Take the shorter ones (${offer.episodes} episodes)` : 'Take the shorter one')

/** What happened to it, in a sentence or two. */
export function caseWords(row: FileCase): string {
  const out: string[] = []
  if (row.state === 'kept') return 'You keep this file, whatever the rules say.'
  if (row.found) out.push(`${row.found}.`)
  if (row.state === 'given_up') out.push('Three others were downloaded and none was right, so no more are.')
  if (row.state === 'downloading' && row.release) out.push(row.check ? `It is here: ${row.release}.` : row.pack ? `On its way, a season pack: ${row.release}. Only episodes a rule met are taken from it.` : `On its way: ${row.release}.`)
  if (row.check) out.push(checkWords(row.check))
  if (row.note && row.note !== `${row.offer?.release}: ${row.offer?.why}`) out.push(row.note)
  if (row.offer) out.push(offerWords(row.offer))
  if (row.state !== 'solved') {
    if (row.versionState === 'ready' && row.state !== 'converting') out.push('A version that plays everywhere is ready meanwhile.')
    else if (row.versionState === 'waiting') out.push('A version waits to be made.')
    else if (row.versionState === 'making') out.push('A version is being made.')
    else if (row.versionReason) out.push(row.versionReason)
  }
  return out.map((line) => (/[.!?]$/.test(line) ? line : `${line}.`)).join(' ')
}
