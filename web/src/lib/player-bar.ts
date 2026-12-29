// What the player's own bar shows: times, the small pictures and the parts of a film. docs/streaming/api.md,
// "Small pictures while seeking".

import type { Mark } from './skipping'

export interface Previews {
  /** `{n}` is the number of the sheet, from 0. */
  url: string
  interval: number
  count: number
  width: number
  height: number
  columns: number
  rows: number
}

export interface Chapter {
  start: number
  end: number
  title: string | null
}

/** 754 as 12:34, 4354 as 1:12:34; with `long` always with hours, so that the width stays. */
export function clock(seconds: number, long = false): string {
  const s = Math.max(0, Math.floor(Number.isFinite(seconds) ? seconds : 0))
  const [hours, minutes, rest] = [Math.floor(s / 3600), Math.floor(s / 60) % 60, String(s % 60).padStart(2, '0')]
  return hours > 0 || long ? `${hours}:${String(minutes).padStart(2, '0')}:${rest}` : `${minutes}:${rest}`
}

/** 4354 as "1 hour 12 minutes 34 seconds", for a screen reader. */
export function spoken(seconds: number): string {
  const s = Math.max(0, Math.floor(Number.isFinite(seconds) ? seconds : 0))
  const words = (n: number, unit: string) => (n === 0 ? [] : [`${n} ${unit}${n === 1 ? '' : 's'}`])
  const all = [...words(Math.floor(s / 3600), 'hour'), ...words(Math.floor(s / 60) % 60, 'minute'), ...words(s % 60, 'second')]
  return all.join(' ') || '0 seconds'
}

/** Which sheet has the picture of a moment, and where on it, in pixels of the sheet. */
export function pictureAt(p: Previews, seconds: number): { sheet: number; x: number; y: number } {
  const n = Math.min(Math.max(0, Math.floor(seconds / p.interval)), p.count - 1)
  const each = p.columns * p.rows
  const place = n % each
  return { sheet: Math.floor(n / each), x: (place % p.columns) * p.width, y: Math.floor(place / p.columns) * p.height }
}

/** How much smaller or larger a picture is drawn to fit into this room. */
export function fit(p: Previews, width: number, height: number): number {
  return Math.min(width / p.width, height / p.height)
}

/** Chapters worth a line on the bar: those that begin inside the film. One alone divides nothing. */
export function chapterStarts(chapters: Chapter[], duration: number): number[] {
  return chapters.map((c) => c.start).filter((s) => s > 1 && s < duration - 1)
}

/** What a moment lies in: the part that can be skipped, and the chapter when that says more. */
export function partAt(seconds: number, chapters: Chapter[], marks: Mark[]): string {
  const mark = marks.find((m) => seconds >= m.start && seconds < m.end)
  const n = chapters.length > 1 ? chapters.findLastIndex((c) => seconds >= c.start) : -1
  const chapter = n < 0 ? '' : chapters[n].title?.trim() || `Chapter ${n + 1}`
  const part = mark ? mark.kind[0].toUpperCase() + mark.kind.slice(1) : ''
  return part && chapter && part.toLowerCase() !== chapter.toLowerCase() ? `${part} · ${chapter}` : part || chapter
}
