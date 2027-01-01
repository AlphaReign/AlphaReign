/** The line above the releases of a movie or an episode. */
export const foundLine = (kind: 'movie' | 'episode', found: number, allowed: number) =>
  `${found} found for this ${kind}, ${allowed} allowed by the quality profile and rules.`
