import type { LibraryKind, TypeSettings } from '@/lib/api'

export const TYPE_SETTINGS_DEFAULT: TypeSettings = {
  dualAudio: 'any',
  anidb: true,
  absoluteNumbers: true,
  searchAfterDays: null,
  maxGb: null,
  albumKinds: null,
  checkComplete: null,
  writeTags: null,
}

export const TYPE_SETTINGS_TITLE: Record<LibraryKind, string> = {
  movie: 'Movie settings',
  series: 'Series settings',
  anime: 'Anime settings',
  music: 'Music settings',
}
