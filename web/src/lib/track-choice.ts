// The subtitles and the sound a person chose for a show: as language and kind, never as the number of a track.

import type { PlayTrack, TrackSettings, TrackWanted } from './api.ts'

/** What is sent to the server when somebody picks a track in the player's menu. */
export function wantedOf(track: PlayTrack): TrackWanted {
  return { language: track.language, kind: track.kind, title: track.title }
}

const LANGUAGES =
  'ar bg ca cs da de el en es et fa fi fr he hi hr hu id is it ja ko lt lv ms nl no pl pt ro ru sk sl sr sv ta te th tr uk vi zh'.split(' ')

/** The languages to choose a default from, by name. */
export function languages(): { code: string; name: string }[] {
  return LANGUAGES.map((code) => ({ code, name: languageName(code) })).sort((a, b) => a.name.localeCompare(b.name))
}

export function languageName(code: string): string {
  try {
    return new Intl.DisplayNames(['en'], { type: 'language' }).of(code) ?? code
  } catch {
    return code
  }
}

/** What a select shows for the default subtitles: nothing chosen, `off`, or a language. */
export function subtitleValue(settings: TrackSettings | undefined): string {
  const subtitle = settings?.subtitle
  return !subtitle ? '' : subtitle === 'off' ? 'off' : (subtitle.language ?? '')
}

/** The change for another language, with the kind that was chosen before. */
export function subtitleChange(settings: TrackSettings | undefined, value: string): TrackSettings {
  if (value === '') return { subtitle: null }
  if (value === 'off') return { subtitle: 'off' }
  const before = settings?.subtitle
  return { subtitle: { language: value, kind: before && before !== 'off' ? before.kind : 'full' } }
}
