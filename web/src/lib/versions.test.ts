import assert from 'node:assert/strict'
import { test } from 'node:test'

import type { ConversionSettings, VersionEstimate } from './api.ts'
import { estimateWords, known, settingsWords, sizeName, sourceWords, spaceRange, workRange } from './versions.ts'

const none: VersionEstimate = {
  files: 0,
  make: 0,
  sampleOnly: 0,
  native: 0,
  unread: 0,
  secondsLow: 0,
  secondsHigh: 0,
  bytesLow: 0,
  bytesHigh: 0,
  replacesBytes: 0,
  tested: 0,
  made: 0,
  testing: null,
  waitsFor: null,
  freeBytes: null,
}
const GB = 1024 ** 3

test('count, hours and space are told before anything starts', () => {
  const some = { ...none, files: 12, make: 9, native: 1, unread: 2, secondsLow: 7300, secondsHigh: 18_000 }
  assert.deepEqual(estimateWords({ ...some, bytesLow: 21 * GB, bytesHigh: 34 * GB, freeBytes: 1024 * GB }), [
    '9 files to convert: 2 to 5 hours of work while nobody watches, and 21 to 34 GB of space (1.0 TB are free).',
    '1 file already plays on every device and is left alone.',
    '2 files were not read yet and are not in these numbers.',
  ])
  assert.equal(estimateWords(none).length, 1)
  assert.equal(estimateWords({ ...some, native: 0, unread: 0, replacesBytes: GB }).length, 2)
})

test('a range has no more digits than it deserves', () => {
  assert.equal(workRange(20, 70), 'about a minute')
  assert.equal(workRange(312, 1510), '5 to 25 minutes')
  assert.equal(workRange(2400, 9000), '40 minutes to 3 hours')
  assert.equal(workRange(271_000, 378_000), '75 to 110 hours')
  assert.equal(workRange(36_000, 36_500), 'about 10 hours')
  assert.equal(spaceRange(0.4 * 1024 * GB, 1.3 * 1024 * GB), '0.4 to 1.3 TB')
  assert.equal(spaceRange(142 * 1024 ** 2, 388 * 1024 ** 2), '140 to 390 MB')
})

test('a guess is called a guess', () => {
  assert.match(sourceWords(none), /rough guess/)
  assert.equal(sourceWords({ ...none, tested: 5 }), 'Reckoned from short tests of 5 files. After the first five it is corrected.')
  assert.equal(sourceWords({ ...none, made: 5, tested: 2 }), 'Reckoned from the 5 files made so far and short tests of 2 more.')
  const first = { ...none, files: 9, make: 9, testing: { done: 0, of: 5 } }
  assert.deepEqual([known(first), estimateWords(first)[0]], [false, '9 files to convert.'])
  assert.match(sourceWords(first), /come with the first/)
  assert.ok(known({ ...first, tested: 1 }) && known(none))
  assert.match(sourceWords({ ...none, testing: { done: 1, of: 5 }, waitsFor: 'playback' }), /1 done.*nobody watches/)
})

test('a wide film has the name of its width', () => {
  assert.deepEqual([sizeName(1920, 800), sizeName(1920, 1080), sizeName(3840, 1600), sizeName(1280, 720), sizeName(640, 360)], ['1080p', '1080p', '4K', '720p', '360p'])
  assert.equal(sizeName(null, null), null)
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
