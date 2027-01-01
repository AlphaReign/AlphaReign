// When playing fails, the player goes on by itself: it tells the server what failed, and the server gives
// the next way. This is the player's half of docs/streaming/api.md, "Going on by itself when playing fails":
// what counts as failed, how long to wait, and when to stop.

/** `larger` is no failure: the server offered a larger picture, and it is taken the same way. */
export type Failed = 'open' | 'decode' | 'network' | 'stalled' | 'larger'

/** Seconds without a picture, or in one long stand, after which a way counts as failed. */
const LONG = 45
/** Seconds within which something must have arrived for the line to count as slow and not as silent. */
const RECENT = 10
/** So many starts for one play without a minute of playing between them, and no more. */
const MOST_STARTS = 12
/** The waits before each new try when the server cannot be reached, in milliseconds. */
const WAITS = [1000, 3000, 10_000]

/** What the video element says, once a second. */
export interface Look {
  position: number
  /** Paused, at the end, or being moved by the person: it need not play now. */
  still: boolean
  /** It has a picture for this place. */
  picture: boolean
  /** Bytes of the film that came so far, for this stream; any number that only grows. */
  arrived?: number
  /** Something of this place is there already. Then no picture is not the fault of the line. */
  buffered?: boolean
}

export class GoingOn {
  #starts = 0
  #lost = 0
  #played = 0
  #begun = false
  #last: number | null = null
  /** It moved since the last start, stand or jump: only then a stop is a stand. */
  #runs = false
  #standing = 0
  #seconds = 0
  #stands: number[] = []
  #arrived = 0
  /** The second in which something came last. */
  #cameAt = -RECENT

  /** A person chose something, or asked to try again: everything counts anew. */
  anew() {
    this.#starts = 0
    this.#lost = 0
    this.#played = 0
  }

  /** Another stream begins. */
  starts() {
    this.#starts += 1
    this.#begun = false
    this.#last = null
    this.#runs = false
    this.#standing = 0
    this.#played = 0
    this.#stands = []
    this.#arrived = 0
    this.#cameAt = this.#seconds - RECENT
  }

  /** Whether this stream showed a picture yet. */
  get begun() {
    return this.#begun
  }

  /** Once a second while a stream is there. Says what failed, or null. */
  look({ position, still, picture, arrived = 0, buffered = false }: Look): Failed | null {
    this.#seconds += 1
    if (arrived > this.#arrived) this.#cameAt = this.#seconds
    this.#arrived = arrived
    const moved = this.#last === null ? 0 : position - this.#last
    this.#last = position
    if (picture && !this.#begun) {
      this.#begun = true
      this.#standing = 0
    }
    if (still || moved < 0 || moved > 4) {
      this.#runs = false
      this.#standing = 0
      return null
    }
    if (moved > 0) {
      this.#runs = true
      this.#standing = 0
      this.#played += moved
      if (this.#played >= 30) this.#lost = 0
      if (this.#played >= 60) this.#starts = 1
      return null
    }
    this.#standing += 1
    if (this.#standing >= LONG) {
      // Still on its way: the line is too slow for it. The device was never asked whether it can play this.
      const coming = !buffered && this.#seconds - this.#cameAt < RECENT
      return this.#begun || coming ? 'stalled' : 'open'
    }
    if (!this.#runs) return null
    this.#runs = false
    this.#stands = [...this.#stands.filter((at) => this.#seconds - at < 60), this.#seconds]
    return this.#stands.length >= 3 ? 'stalled' : null
  }

  /** After a failure: how long to wait before the next start, or the sentence to end with. */
  after(failed: Failed): { wait: number } | { end: string } {
    if (this.#starts >= MOST_STARTS) return { end: `This does not play here. It was tried ${MOST_STARTS} times.` }
    if (failed !== 'network') return { wait: 0 }
    const wait = WAITS[this.#lost]
    if (wait === undefined) return { end: 'The server cannot be reached. Look at the connection and try again.' }
    this.#lost += 1
    return { wait }
  }
}

/** What an answer to a piece of the stream says: 409 is "too slow", 500 a picture that cannot be made. */
export function failedPiece(status: number | undefined): Failed {
  if (status === 409) return 'stalled'
  return status !== undefined && status >= 500 && status !== 502 && status !== 503 && status !== 504 ? 'decode' : 'network'
}
