// Pure preference merge helper used for optimistic cache updates.

import type { Preferences } from './api.ts'

/** Merge a partial preference update into the cached preferences, matching server semantics. */
export function mergePreferences(current: Preferences | undefined, change: Preferences): Preferences {
  const next: Preferences = { ...current, ...change }
  if (change.library === 0) {
    delete next.library
  }
  if (change.skip) {
    next.skip = { ...current?.skip, ...change.skip }
  }
  if (change.tracks) {
    const tracks = { ...current?.tracks, ...change.tracks }
    if (tracks.subtitle === null) delete tracks.subtitle
    if (tracks.audio === null) delete tracks.audio
    next.tracks = tracks
  }
  if (change.libraryViews) {
    const views = { ...current?.libraryViews }
    for (const [key, value] of Object.entries(change.libraryViews)) {
      if (value === null) delete views[key]
      else views[key] = value
    }
    next.libraryViews = views
  }
  return next
}
