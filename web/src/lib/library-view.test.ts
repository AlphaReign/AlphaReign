import { test } from 'node:test'
import assert from 'node:assert/strict'
import { chipsOf, goesDown, libraryViewParams, listQuery, readLibraryView, readWatchView, tidyView, turned, withWatchView, yearWords } from './library-view.ts'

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

test('what is chosen to watch by is in the address, and what is as usual is not kept', () => {
  assert.equal(readWatchView(new URLSearchParams('library=films&q=x')), null)
  const view = { sort: 'added' as const, genre: 'Comedy|Drama', year: '1990-1999', rating: '7', watched: 'no' as const }
  const address = withWatchView(new URLSearchParams('library=films'), view)
  assert.equal(address.get('library'), 'films')
  assert.deepEqual(readWatchView(address), view)
  assert.deepEqual(tidyView({ sort: 'added', order: 'desc', genre: ' |', year: 'x', rating: '0', watched: 'maybe' }), { sort: 'added' })
  assert.deepEqual(tidyView({ sort: 'name', order: 'asc' }), {})
  // As usual, chosen on purpose: what is remembered does not come back.
  assert.deepEqual(readWatchView(withWatchView(address, {})), {})
})

test('the order turns round', () => {
  assert.equal(goesDown({}), false)
  assert.equal(goesDown({ sort: 'year' }), true)
  assert.deepEqual(turned({}), { order: 'desc' })
  assert.deepEqual(turned({ order: 'desc' }), {})
  assert.deepEqual(turned({ sort: 'year' }), { sort: 'year', order: 'asc' })
})

test('each filter has a chip that takes it away', () => {
  const view = { sort: 'year' as const, genre: 'Comedy|Drama', year: '2020-', rating: '6', watched: 'started' as const }
  const chips = chipsOf(view)
  assert.deepEqual(
    chips.map((chip) => chip.words),
    ['Comedy', 'Drama', 'since 2020', 'Rated 6 or more', 'Started'],
  )
  assert.deepEqual(chips[0].without, { ...view, genre: 'Drama' })
  assert.deepEqual(chips[4].without, { sort: 'year', genre: 'Comedy|Drama', year: '2020-', rating: '6' })
  assert.deepEqual(['1990-1999', '1994', '1990-2001', '-1950'].map(yearWords), ['1990s', '1994', '1990 to 2001', 'until 1950'])
})

test('the server is asked with the library, the words and the view', () => {
  assert.equal(listQuery(null, {}, ' '), '')
  assert.equal(listQuery(3, { sort: 'rating', watched: 'no' }, ' dark '), 'library=3&q=dark&sort=rating&watched=no')
})
