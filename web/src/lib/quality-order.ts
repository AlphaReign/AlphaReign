/**
 * The qualities of a profile after one is ticked or unticked. The server goes by the order of this list, so those that are there
 * keep theirs; a new one comes before the first that the server's own list (`all`, best first) has after it.
 */
export function withQuality(chosen: string[], quality: string, on: boolean, all: string[]): string[] {
  const others = chosen.filter((one) => one !== quality)
  if (!on) return others
  if (chosen.includes(quality)) return chosen
  const rank = (one: string) => (all.includes(one) ? all.indexOf(one) : all.length)
  const next = others.findIndex((one) => rank(one) > rank(quality))
  return next < 0 ? [...others, quality] : others.toSpliced(next, 0, quality)
}
