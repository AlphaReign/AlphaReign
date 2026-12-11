import { test } from 'node:test'
import assert from 'node:assert/strict'
import { isOtherVersion, versionLabel } from './version.ts'

test('a page built for another version than the server says it is notices', () => {
  assert.equal(isOtherVersion('0.1.5', '0.1.4'), true)
  assert.equal(isOtherVersion('0.1.5', '0.1.5'), false)
  assert.equal(isOtherVersion(' 0.1.5 ', '0.1.5'), false)
  // Nothing to go by is no reason to reload.
  assert.equal(isOtherVersion(undefined, '0.1.5'), false)
  assert.equal(isOtherVersion('', '0.1.5'), false)
  assert.equal(isOtherVersion('0.1.5', 'unknown'), false)
})

test('the menu shows the version of the running server, and nothing when it is not known', () => {
  assert.equal(versionLabel('0.1.9'), 'AlphaReign 0.1.9')
  assert.equal(versionLabel('v0.1.10'), 'AlphaReign 0.1.10')
  assert.equal(versionLabel(''), null)
  assert.equal(versionLabel('unknown'), null)
  assert.equal(versionLabel(undefined), null)
})
