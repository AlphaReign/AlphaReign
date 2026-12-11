import { test } from 'node:test'
import assert from 'node:assert/strict'
import { isOtherVersion } from './version.ts'

test('a page built for another version than the server says it is notices', () => {
  assert.equal(isOtherVersion('0.1.5', '0.1.4'), true)
  assert.equal(isOtherVersion('0.1.5', '0.1.5'), false)
  assert.equal(isOtherVersion(' 0.1.5 ', '0.1.5'), false)
  // Nothing to go by is no reason to reload.
  assert.equal(isOtherVersion(undefined, '0.1.5'), false)
  assert.equal(isOtherVersion('', '0.1.5'), false)
  assert.equal(isOtherVersion('0.1.5', 'unknown'), false)
})
