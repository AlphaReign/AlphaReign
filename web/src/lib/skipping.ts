// Skipping the recap, intro, credits and preview: docs/streaming/api.md, "Skipping intro, recap and credits".

export type SkipKind = 'recap' | 'intro' | 'credits' | 'preview'
export type SkipChoice = 'never' | 'ask' | 'always'
export type SkipChoices = Partial<Record<SkipKind, SkipChoice>>

export const SKIP_KINDS: { kind: SkipKind; name: string; help: string }[] = [
  { kind: 'recap', name: 'Recap', help: 'What happened before.' },
  { kind: 'intro', name: 'Intro', help: 'The opening of a series.' },
  { kind: 'credits', name: 'Credits', help: 'Always: the next episode starts at once.' },
  { kind: 'preview', name: 'Preview', help: 'What comes in the next episode.' },
]

export const SKIP_CHOICES: { value: SkipChoice; name: string }[] = [
  { value: 'never', name: 'Never' },
  { value: 'ask', name: 'Ask' },
  { value: 'always', name: 'Always' },
]

export interface Mark {
  kind: SkipKind
  start: number
  end: number
  /** Where skipping goes; null: nothing follows, so to the next episode. */
  to: number | null
  source: string
}

const choiceOf = (choices: SkipChoices, kind: SkipKind): SkipChoice => {
  const choice = choices[kind]
  return choice === 'never' || choice === 'always' ? choice : 'ask'
}

export interface SkipLook {
  /** Go there now, by itself. */
  jump: Mark | null
  /** Offer a button for this one. */
  offer: Mark | null
  /** Show Up next already: the credits run. */
  upNext: boolean
}

/** Watches where playing is. One for a play of an item: it goes on when another stream takes over. */
export class Skipper {
  #done = new Set<string>()
  #last: number | null = null
  #inside: string | null = null

  look(position: number, marks: Mark[], choices: SkipChoices, hasNext: boolean): SkipLook {
    const mark = marks.find((m) => position >= m.start && position < m.end)
    const key = mark ? `${mark.kind}:${mark.start}` : null
    // Moved by hand, or playing began in the middle: what it lands in is not skipped by itself.
    const byHand = this.#last === null ? position >= 2 : position - this.#last > 3 || position - this.#last < -0.5
    if (key && key !== this.#inside && byHand) this.#done.add(key)
    this.#inside = key
    this.#last = position
    const leads = mark && (mark.to !== null || hasNext) ? mark : null
    const choice = leads ? choiceOf(choices, leads.kind) : 'never'
    if (leads && key && choice === 'always' && !this.#done.has(key)) {
      this.#done.add(key)
      if (leads.to !== null) this.moved(leads.to)
      return { jump: leads, offer: null, upNext: false }
    }
    const upNext =
      hasNext && choiceOf(choices, 'credits') !== 'never' && marks.some((m) => m.kind === 'credits' && m.to === null && position >= m.start)
    return { jump: null, offer: leads && choice !== 'never' && !(leads.to === null && upNext) ? leads : null, upNext }
  }

  /** The player itself goes there, so the next look does not take it for the person's hand. */
  moved(position: number) {
    this.#last = position
    this.#inside = null
  }
}

/** "Intro skipped", or "Recap and intro skipped" when one followed the other. */
export function skippedWords(kinds: SkipKind[]): string {
  const words = kinds.join(' and ')
  return `${words.charAt(0).toUpperCase()}${words.slice(1)} skipped`
}
