import assert from 'node:assert/strict'
import { test } from 'node:test'
import type { TakeoverRule } from './api.ts'
import { changedRules, choicesToSend, deletesText, inShort, longTime, roomText, searchText } from './takeover-list.ts'

const GB = 1024 ** 3
const search = { files: 0, atNight: true, mostFiles: 20, mostCalls: 300, nights: 0 }

test('the summary says first what is deleted, also when it is nothing', () => {
  const none = inShort({ onlyLooking: false, counts: { stays: { files: 3, bytes: GB }, moved: { files: 1, bytes: GB } } })
  assert.deepEqual(
    none.map((line) => line.text),
    ['Nothing is deleted', '1 file goes to another folder', '3 files stay as they are'],
  )
  assert.equal(inShort({ onlyLooking: false, counts: { deleted: { files: 2, bytes: GB } } })[0].text, '2 files are deleted later')
})

test('when it is only for looking, renaming is said to happen by hand', () => {
  const [, line] = inShort({ onlyLooking: true, counts: { renamed: { files: 1, bytes: GB } } })
  assert.equal(line.text, '1 file would get another name')
  assert.match(line.means, /does not happen by itself/)
})

test('more or less room is said as the guess it is', () => {
  assert.equal(roomText({ counts: {}, fetchedBytes: 0, betterBytes: 0 }), 'It takes no more room than now.')
  const text = roomText({
    counts: { deleted: { files: 1, bytes: GB }, fetched: { files: 2, bytes: 0 }, better: { files: 1, bytes: GB } },
    fetchedBytes: 2 * GB,
    betterBytes: null,
  })
  assert.match(text, /^1(\.0)? GB less by what is deleted\. About 2(\.0)? GB more for what is missing, for better files nobody can say how much\./)
  assert.match(text, /guess/)
})

test('a large number of better files is shown as the nights it takes', () => {
  assert.equal(searchText(search), null)
  const text = searchText({ ...search, files: 9500, nights: 475 }) ?? ''
  assert.match(text, /475 nights or more, about 1 year and 4 months: at most 20 better files a night, and 300 questions/)
  assert.match(searchText({ ...search, files: 40, nights: 1, atNight: false, mostFiles: 40 }) ?? '', /1 day or more: about 40 files a day/)
  assert.match(searchText({ ...search, files: 1, nights: null }) ?? '', /no indexer can be asked/)
  assert.equal(longTime(30), '')
  assert.equal(longTime(365), 'about 1 year')
})

test('only a choice that is another one than before asks for a new list', () => {
  const rule = (key: string, chosen: TakeoverRule['chosen']): TakeoverRule => ({
    key,
    about: 'Rule',
    name: key,
    theirs: 'a',
    ours: 'b',
    verdict: 'differs',
    notes: [],
    chosen,
    titles: 1,
    deletes: null,
  })
  const rules = [rule('names', 'ours'), rule('jit:1', 'theirs'), rule('tags:1', null)]
  assert.deepEqual(changedRules(rules, {}), [])
  assert.deepEqual(changedRules(rules, { names: 'ours', 'jit:1': 'ours', 'tags:1': 'ours' }), ['jit:1'])
  assert.deepEqual(choicesToSend({ names: 'ours', a: 'theirs' }, { names: 'theirs' }), { names: 'theirs', a: 'theirs' })
})

test('what just-in-time deletes is said before it is chosen', () => {
  assert.match(deletesText([2, GB]), /^With ours 2 files \(1(\.0)? GB\) would be deleted, as everybody who asked for them has watched them: not at once/)
  assert.match(deletesText([0, 0]), /^With ours nothing would be deleted now\. Later each other one goes/)
})
