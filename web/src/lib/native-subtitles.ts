// Native TextTrack synchronization for Safari HLS and direct-play WebVTT tracks (when hls.js is not active).

export interface NativeTextTrack {
  kind: string
  mode: TextTrackMode
  language?: string
  label?: string
}

export interface SubtitleTrackInfo {
  index: number
  codec: string
  language?: string | null
  title?: string | null
}

const HLS_TEXT_CODECS = new Set(['subrip', 'webvtt', 'mov_text', 'text', 'ass', 'ssa'])

export function isHlsTextSubtitle(codec: string): boolean {
  return HLS_TEXT_CODECS.has(codec.toLowerCase())
}

function normLang(lang: string | null | undefined): string {
  return lang ? lang.toLowerCase().split(/[-_]/)[0].slice(0, 2) : ''
}

/**
 * Synchronize native `video.textTracks` with the viewer's chosen subtitle track.
 * Sets every subtitle/caption track to `'disabled'` when `selectedIndex` is `null`.
 * Returns `true` if the requested state was applied (all off, or a matching track was set to `'showing'`).
 */
export function syncNativeTextTracks(
  textTracks: ArrayLike<NativeTextTrack> | null | undefined,
  subtitles: readonly SubtitleTrackInfo[],
  selectedIndex: number | null,
  isDirect: boolean,
): boolean {
  if (!textTracks) return false
  const subTracks: NativeTextTrack[] = []
  for (let i = 0; i < textTracks.length; i++) {
    const track = textTracks[i]
    if (track && (track.kind === 'subtitles' || track.kind === 'captions')) {
      subTracks.push(track)
    }
  }
  if (selectedIndex === null) {
    for (const track of subTracks) track.mode = 'disabled'
    return true
  }
  if (subTracks.length === 0) return false
  if (isDirect) {
    for (let i = 0; i < subTracks.length; i++) {
      subTracks[i].mode = i === 0 ? 'showing' : 'disabled'
    }
    return true
  }
  const hlsSubs = subtitles.filter((s) => isHlsTextSubtitle(s.codec))
  let targetIdx = hlsSubs.findIndex((s) => s.index === selectedIndex)
  if (targetIdx < 0 || targetIdx >= subTracks.length) {
    const chosen = subtitles.find((s) => s.index === selectedIndex)
    const chosenLang = normLang(chosen?.language)
    targetIdx = subTracks.findIndex(
      (t) =>
        (chosen?.title && t.label && t.label.toLowerCase() === chosen.title.toLowerCase()) ||
        (chosenLang !== '' && normLang(t.language) === chosenLang),
    )
  }
  if (targetIdx < 0) {
    for (const track of subTracks) track.mode = 'disabled'
    return false
  }
  for (let i = 0; i < subTracks.length; i++) {
    subTracks[i].mode = i === targetIdx ? 'showing' : 'disabled'
  }
  return true
}
