import assert from 'node:assert/strict'
import { test } from 'node:test'

import type { DeviceDownload } from './api.ts'
import { downloadStatus } from './device-downloads.ts'

const download = (over: Partial<DeviceDownload>): DeviceDownload => ({
  id: 1,
  deviceName: 'Phone',
  titleId: 1,
  titleName: 'Horizon',
  itemName: null,
  seasonNumber: 1,
  episodeNumber: 1,
  quality: 'original',
  state: 'preparing',
  sizeBytes: null,
  error: null,
  waitingFor: null,
  attempts: 0,
  retryAt: null,
  updatedAt: 0,
  ...over,
})

test('a download that failed says why and can be tried again', () => {
  const failed = downloadStatus(download({ state: 'failed', attempts: 4, error: 'The disk is full.' }), 1000)
  assert.deepEqual([failed.problem, failed.canRetry], ['The disk is full.', true])
  const pause = downloadStatus(download({ attempts: 2, retryAt: 2800, error: 'No.' }), 1000)
  assert.deepEqual([pause.text, pause.problem, pause.canRetry], ['Failed so far, tried again in 30 minutes', 'No.', true])
})

test('a download that waits says for what', () => {
  assert.equal(downloadStatus(download({ waitingFor: 'space' }), 0).text, 'Waits for room on the server')
  assert.equal(downloadStatus(download({ waitingFor: 'playback' }), 0).text, 'Waits while somebody watches')
  assert.equal(downloadStatus(download({ waitingFor: 'turn' }), 0).text, 'Waits for its turn to be prepared')
})

test('what goes well has nothing to try again', () => {
  for (const state of ['waiting_for_server', 'preparing', 'ready', 'downloaded'] as const) {
    assert.equal(downloadStatus(download({ state }), 1000).canRetry, false)
  }
})
