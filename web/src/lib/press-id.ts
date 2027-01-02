/** An id nobody else has. `crypto.randomUUID` is only there over https, and many servers at home are on http. */
export const newId = () => Array.from(crypto.getRandomValues(new Uint8Array(16)), (byte) => byte.toString(16).padStart(2, '0')).join('')

/**
 * The id of a press on a button that must count once. Pressed again for the same thing it is the same id, until the
 * server has answered: when the answer was lost, the second press gets that of the first and begins nothing twice.
 */
export function pressing(make: () => string = newId) {
  let last: { what: string; id: string } | null = null
  return {
    idFor(what: unknown): string {
      const now = JSON.stringify(what)
      if (last?.what !== now) last = { what: now, id: make() }
      return last.id
    },
    answered() {
      last = null
    },
  }
}
