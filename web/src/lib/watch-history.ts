import { reasonWords } from './play-reasons.ts'

/** The start of a day ("2026-12-22") here, in Unix seconds; `plus` days later. */
function dayStart(day: string, plus = 0): number | null {
  const [y, m, d] = day.split('-').map(Number)
  if (!y || !m || !d) return null
  return Math.floor(new Date(y, m - 1, d + plus).getTime() / 1000)
}

/** The page's address as the server's query: days become times, the last day counts whole. */
export function historyQuery(params: URLSearchParams): string {
  const out = new URLSearchParams()
  for (const key of ['q', 'user', 'library', 'device', 'method', 'finished']) {
    const value = params.get(key)?.trim()
    if (value) out.set(key, value)
  }
  const from = dayStart(params.get('from') ?? '')
  const to = dayStart(params.get('to') ?? '', 1)
  if (from !== null) out.set('from', String(from))
  if (to !== null) out.set('to', String(to))
  return out.toString()
}

const HOW = { direct: 'played as it is', remux: 'repackaged, same quality', transcode: 'converted' }

/** How it was sent, and why it was converted. The history is about any device, not this browser. */
export function playedWords(play: { method: keyof typeof HOW; reasons: string[]; height: number | null }): string {
  const height = play.method === 'transcode' && play.height ? ` to ${play.height}p` : ''
  const why = play.method === 'transcode' ? reasonWords(play.reasons).replaceAll('this browser', 'the device').replaceAll('this screen', 'the screen') : ''
  return `${HOW[play.method]}${height}${why ? `: ${why}` : ''}`
}

/** "Mon, Dec 22, 7:05 PM to 8:40 PM"; with the year when it is not this one. */
export function whenWords(startedAt: number, endedAt: number, now = new Date()): string {
  const start = new Date(startedAt * 1000)
  const end = new Date(endedAt * 1000)
  const year = start.getFullYear() === now.getFullYear() ? undefined : ('numeric' as const)
  const day = start.toLocaleDateString(undefined, { weekday: 'short', month: 'short', day: 'numeric', year })
  const time = (d: Date) => d.toLocaleTimeString(undefined, { hour: 'numeric', minute: '2-digit' })
  return `${day}, ${time(start)} to ${time(end)}`
}
