import assert from 'node:assert/strict'
import { test } from 'node:test'

import { historyQuery, playedWords } from './watch-history.ts'

test('days become times, and the last day counts whole', () => {
  const q = new URLSearchParams(historyQuery(new URLSearchParams('from=2026-12-01&to=2026-12-01&user=3&q=%20dune%20&other=1')))
  assert.equal(Number(q.get('to')) - Number(q.get('from')), 86400)
  assert.equal(new Date(Number(q.get('from')) * 1000).getHours(), 0)
  assert.equal(q.get('q'), 'dune')
  assert.equal(q.get('user'), '3')
  assert.equal(q.get('other'), null)
  assert.equal(historyQuery(new URLSearchParams('from=nonsense&q=')), '')
})

test('says how it was played, about the device', () => {
  assert.equal(playedWords({ method: 'direct', reasons: [], height: 2160 }), 'played as it is')
  assert.equal(playedWords({ method: 'transcode', reasons: ['hdr_not_supported'], height: 1080 }), 'converted to 1080p: the screen does not show HDR')
})
