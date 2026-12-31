import assert from 'node:assert/strict'
import { test } from 'node:test'

import { type NativeTextTrack, syncNativeTextTracks } from './native-subtitles.ts'

function makeTrack(opts: Partial<NativeTextTrack> = {}): NativeTextTrack {
  return { kind: 'subtitles', mode: 'disabled', language: '', label: '', ...opts }
}

test('disables all subtitle and caption tracks when Off is chosen', () => {
  const tracks = [
    makeTrack({ mode: 'showing', language: 'en' }),
    makeTrack({ kind: 'captions', mode: 'showing', language: 'es' }),
    makeTrack({ kind: 'chapters', mode: 'hidden' }),
  ]
  const applied = syncNativeTextTracks(tracks, [{ index: 2, codec: 'subrip', language: 'eng' }], null, false)
  assert.equal(applied, true)
  assert.equal(tracks[0].mode, 'disabled')
  assert.equal(tracks[1].mode, 'disabled')
  assert.equal(tracks[2].mode, 'hidden')
})

test('activates the matching HLS text subtitle track by playlist order and disables others', () => {
  const subtitles = [
    { index: 2, codec: 'hdmv_pgs_subtitle', language: 'eng' },
    { index: 3, codec: 'subrip', language: 'eng', title: 'English' },
    { index: 4, codec: 'ass', language: 'jpn', title: 'Japanese' },
  ]
  const native = [
    makeTrack({ mode: 'showing', language: 'en', label: 'English' }),
    makeTrack({ mode: 'disabled', language: 'ja', label: 'Japanese' }),
  ]
  const applied = syncNativeTextTracks(native, subtitles, 4, false)
  assert.equal(applied, true)
  assert.equal(native[0].mode, 'disabled')
  assert.equal(native[1].mode, 'showing')
})

test('enables the single direct-play WebVTT track when direct playing', () => {
  const native = [makeTrack({ mode: 'disabled' })]
  const applied = syncNativeTextTracks(native, [{ index: 5, codec: 'subrip', language: 'eng' }], 5, true)
  assert.equal(applied, true)
  assert.equal(native[0].mode, 'showing')
})

test('returns false when no native subtitle tracks are loaded yet', () => {
  const applied = syncNativeTextTracks([], [{ index: 3, codec: 'subrip', language: 'eng' }], 3, false)
  assert.equal(applied, false)
})
