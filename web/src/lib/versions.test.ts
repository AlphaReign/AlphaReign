import assert from 'node:assert/strict'
import { test } from 'node:test'

import type { ConversionSettings, VersionEstimate } from './api.ts'
import { estimateWords, settingsWords } from './versions.ts'

const none: VersionEstimate = { files: 0, make: 0, sampleOnly: 0, native: 0, unread: 0, seconds: 0, bytes: 0, freeBytes: null }

test('count, hours and space are told before anything starts', () => {
  const words = estimateWords({ ...none, files: 12, make: 9, native: 1, unread: 2, seconds: 7300, bytes: 5 * 1024 ** 3, freeBytes: 1024 ** 4 })
  assert.deepEqual(words, [
    '9 files to convert: about 2 h 1 min of work while nobody watches, and 5.0 GB of space (1.0 TB are free).',
    '1 file already plays on every device and is left alone.',
    '2 files were not read yet and are not in these numbers.',
  ])
  assert.equal(estimateWords(none).length, 1)
})

test('a profile is told in one line', () => {
  const settings: ConversionSettings = {
    copyPicture: true,
    maxHeight: 1080,
    maxMbps: 10,
    quality: 21,
    onlySmaller: false,
    surround: true,
    atmosFirst: true,
  }
  assert.equal(settingsWords(settings), 'Up to 1080p, the original picture is kept when it fits (up to 10 Mb/s) · quality 21')
  const smaller = settingsWords({ ...settings, copyPicture: false, onlySmaller: true, quality: 18 })
  assert.equal(smaller, 'Up to 1080p, always converted · quality 18 · only when much smaller')
})
