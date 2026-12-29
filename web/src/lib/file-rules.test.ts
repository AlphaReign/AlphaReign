import assert from 'node:assert/strict'
import { test } from 'node:test'

import type { FileCase, FileRule, FileRuleFound } from './api.ts'
import { CONDITIONS, caseWords, conditionWords, firstValue, leftWords, startWords, stateWords, takeWords } from './file-rules.ts'

const rule: FileRule = {
  id: 1,
  name: 'Dolby Vision 5',
  readyMade: true,
  condition: 'dolby_vision_5',
  value: '',
  action: 'replace',
  profileId: null,
  libraryIds: [],
  enabled: true,
}
const found: FileRuleFound = { ruleId: 1, files: 9, bytes: 1, leftAlone: 1, unread: 0, list: [] }
const row: FileCase = {
  mediaFileId: 1,
  itemId: 1,
  titleId: 1,
  titleName: 'Made Up Film',
  seasonNumber: null,
  episodeNumber: null,
  ruleId: 1,
  ruleName: 'Dolby Vision 5',
  state: 'searching',
  found: 'It is Dolby Vision 5',
  note: null,
  since: 0,
  updatedAt: 0,
  nextSearchAt: null,
  tries: 0,
  release: null,
  pack: false,
  offer: null,
  versionState: null,
  versionReason: null,
}

test('every condition has a first choice and reads as a sentence', () => {
  for (const { condition, choices, number } of CONDITIONS) {
    assert.equal(firstValue(condition) === '', !choices && !number, condition)
    assert.ok(!conditionWords({ condition, value: firstValue(condition) }).includes('undefined'), condition)
  }
  assert.equal(conditionWords({ condition: 'larger_than', value: '1080' }), 'A picture larger than 1080p')
  assert.equal(conditionWords({ condition: 'too_short', value: '70' }), 'Shorter than 70% of the length it should have')
})

test('before the button is pressed it says what will happen', () => {
  assert.match(startWords(rule, found), /^Another release of 9 files .* Each file stays until .* After 7 days/)
  assert.doesNotMatch(startWords({ ...rule, condition: 'too_short' }, found), /7 days/)
  assert.match(startWords({ ...rule, action: 'mark' }, { ...found, files: 1 }), /^1 file will be marked\. Nothing else happens to it\.$/)
  assert.equal(leftWords(found), '1 file you chose or keep is left alone.')
  assert.equal(leftWords({ ...found, leftAlone: 0 }), null)
})

test('a case says what it is, what happened and what comes', () => {
  assert.equal(caseWords(row), 'It is Dolby Vision 5.')
  assert.equal(caseWords({ ...row, note: 'A.Release: It has 720 lines.', versionState: 'waiting' }), 'It is Dolby Vision 5. A.Release: It has 720 lines. A version waits to be made.')
  assert.equal(caseWords({ ...row, state: 'downloading', release: 'A.Show.S01-PACK', pack: true }), 'It is Dolby Vision 5. On its way, a season pack: A.Show.S01-PACK. Only episodes a rule met are taken from it.')
  assert.equal(stateWords({ ...row, state: 'converting', versionState: 'ready' }), 'Version ready')
  assert.equal(stateWords({ ...row, state: 'converting', versionState: 'failed' }), 'Not converted')
  assert.equal(caseWords({ ...row, state: 'kept' }), 'You keep this file, whatever the rules say.')
})

test('the check of a new file says how far it is and what it waits for', () => {
  const check = { progress: 0.427, speed: 2.1, secondsLeft: 1500, onChip: true, waitsFor: null }
  const on = { ...row, state: 'downloading' as const, release: 'A.Film.2160p', check }
  assert.equal(stateWords(on), 'Being checked')
  assert.match(caseWords(on), /It is here: A\.Film\.2160p\. The new file is read to its end, .*: 42 %, about 25 minutes left, on the graphics chip\.$/)
  assert.match(caseWords({ ...on, check: { ...check, onChip: false, secondsLeft: 9000 } }), /about 3 hours left, on the processor\.$/)
  assert.match(caseWords({ ...on, check: { ...check, waitsFor: 'playback' } }), /42 %\. It waits while somebody watches\.$/)
})

test('a shorter release is offered once, with its days and what the button takes', () => {
  const until = Date.now() / 1000 + 6 * 86_400 + 60
  const offer = { release: 'A.Show.S01-PACK', why: 'It has 23:05 minutes, the file there has 25:10.', pack: true, whole: false, episodes: 7, until }
  const words = caseWords({ ...row, note: `${offer.release}: ${offer.why}`, offer })
  assert.equal(words, `It is Dolby Vision 5. A shorter one is here: ${offer.release}. ${offer.why} You can take it for 6 more days. The rest of the pack is downloaded then.`)
  assert.match(caseWords({ ...row, note: 'B.Release: It has no sound in German.', offer }), /no sound in German\. A shorter one is here/)
  assert.equal(takeWords(offer), 'Take the shorter ones (7 episodes)')
  assert.equal(takeWords({ ...offer, episodes: 1 }), 'Take the shorter one')
})
