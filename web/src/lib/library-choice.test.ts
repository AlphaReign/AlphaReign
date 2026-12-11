import { test } from 'node:test'
import assert from 'node:assert/strict'
import { chooseLibrary, readRemembered, rememberedKey } from './library-choice.ts'

const anime = { id: 1, isDefault: true }
const kids = { id: 2, isDefault: false }

test('the library picked now wins, then the one picked last time, then the default', () => {
  assert.equal(chooseLibrary([anime, kids], 2, null), kids)
  assert.equal(chooseLibrary([anime, kids], null, 2), kids)
  assert.equal(chooseLibrary([anime, kids], 1, 2), anime)
  assert.equal(chooseLibrary([anime, kids], null, null), anime)
})

test('a remembered library that is gone falls back to the default, and with none there is none', () => {
  assert.equal(chooseLibrary([anime, kids], null, 9), anime)
  assert.equal(chooseLibrary([kids], null, null), kids)
  assert.equal(chooseLibrary([], null, 2), undefined)
})

test('the remembered pick is kept per kind and read safely', () => {
  assert.equal(rememberedKey('anime'), 'alphareign.library.anime')
  assert.equal(readRemembered('2'), 2)
  assert.equal(readRemembered(null), null)
  assert.equal(readRemembered('nonsense'), null)
})
