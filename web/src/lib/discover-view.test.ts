import assert from 'node:assert/strict'
import { test } from 'node:test'
import { discoverParams, discoverQuery, listsOf, readDiscoverView, withKind, yearFields, yearsOf } from './discover-view.ts'

const read = (text: string) => readDiscoverView(new URLSearchParams(text))

test('the address says what is shown, and what is as usual is left out', () => {
  const text = 'kind=series&q=dark+water&list=on_the_air&genre=35&year=1990-1999&rating=7&sort=rated'
  assert.equal(discoverParams(read(text)).toString(), text)
  assert.equal(discoverParams(read('')).toString(), '')
  assert.deepEqual(read('kind=films&list=on_the_air&genre=x&year=19&rating=70&sort=best'), {
    kind: 'movie',
    words: '',
    list: 'trending',
    genre: undefined,
    year: undefined,
    rating: undefined,
    sort: undefined,
  })
})

test('the filters go to the server with words too, the list does not', () => {
  assert.equal(discoverQuery(read('list=popular&genre=35&q=dark'), true), 'q=dark&genre=35&kind=movie&owned=show')
  assert.equal(discoverQuery(read('list=popular&year=2020-'), false), 'list=popular&year=2020-&kind=movie&owned=hide')
})

test('another kind keeps the words and the filters, but not a genre of other numbers', () => {
  const series = read('kind=series&q=dark&list=on_the_air&genre=35&year=1999&rating=7')
  assert.equal(discoverParams(withKind(series, 'movie')).toString(), 'q=dark&year=1999&rating=7')
  assert.equal(withKind(series, 'anime').list, 'on_the_air')
  assert.equal(listsOf('music').length, 0)
  assert.equal(listsOf('movie').length, 4)
})

test('years in two fields', () => {
  for (const year of ['1999', '1990-1999', '2020-', '-1950', undefined]) assert.equal(yearsOf(...yearFields(year)), year)
})
