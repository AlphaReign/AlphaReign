import { test } from 'node:test'
import assert from 'node:assert/strict'
import { libraryViewParams, readLibraryView } from './library-view.ts'

test('a view of one library is an address and back', () => {
  const view = { library: 'series-kids', filter: 'on_disk' as const, words: 'dark & stormy' }
  const address = libraryViewParams(view).toString()
  assert.equal(address, 'library=series-kids&show=on-disk&q=dark+%26+stormy')
  assert.deepEqual(readLibraryView(new URLSearchParams(address)), view)
})

test('the default view is a plain address', () => {
  assert.equal(libraryViewParams({ library: null, filter: 'all', words: '' }).toString(), '')
  assert.deepEqual(readLibraryView(new URLSearchParams('')), { library: null, filter: 'all', words: '' })
})

test('an address that was typed wrong shows everything', () => {
  assert.deepEqual(readLibraryView(new URLSearchParams('library=%20&show=sideways')), { library: null, filter: 'all', words: '' })
})
