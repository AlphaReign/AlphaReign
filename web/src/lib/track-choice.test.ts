import assert from 'node:assert/strict'
import { test } from 'node:test'

import { mergePreferences } from './preferences.ts'
import { languages, subtitleChange, subtitleValue, wantedOf } from './track-choice.ts'

test('a track is told by its language, kind and title, not by its number', () => {
  const track = { index: 7, kind: 'forced' as const, language: 'eng', title: 'Signs', codec: 'ass', default: false, forced: true }
  assert.deepEqual(wantedOf(track), { language: 'eng', kind: 'forced', title: 'Signs' })
})

test('the default subtitles keep their kind when only the language changes', () => {
  const settings = { subtitle: { language: 'en', kind: 'hearing_impaired' as const } }
  assert.equal(subtitleValue(settings), 'en')
  assert.equal(subtitleValue({ subtitle: 'off' }), 'off')
  assert.equal(subtitleValue(undefined), '')
  assert.deepEqual(subtitleChange(settings, 'de'), { subtitle: { language: 'de', kind: 'hearing_impaired' } })
  assert.deepEqual(subtitleChange({ subtitle: 'off' }, 'de'), { subtitle: { language: 'de', kind: 'full' } })
  assert.deepEqual(subtitleChange(settings, ''), { subtitle: null })
})

test('the settings for tracks change one by one, and null forgets a default', () => {
  const before = { tracks: { remember: false, subtitle: 'off' as const } }
  assert.deepEqual(mergePreferences(before, { tracks: { audio: { language: 'ja' } } }), {
    tracks: { remember: false, subtitle: 'off', audio: { language: 'ja' } },
  })
  assert.deepEqual(mergePreferences(before, { tracks: { subtitle: null } }), { tracks: { remember: false } })
})

test('the languages are there by name', () => {
  assert.ok(languages().some((l) => l.code === 'ja' && l.name === 'Japanese'))
})
