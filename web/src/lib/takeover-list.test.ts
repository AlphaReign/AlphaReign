import assert from 'node:assert/strict'
import { test } from 'node:test'
import type { OldFolder, TakeoverRule } from './api.ts'
import { changedFolders, changedRules, choicesToSend, copiesText, deletesText, howText, inShort, longTime, roomText, searchText } from './takeover-list.ts'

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

const folder: OldFolder = {
  libraryId: 7,
  library: 'kids-films',
  folder: 'old/kids-films',
  kind: 'movie',
  titles: 3,
  files: { files: 3, bytes: 3 * GB },
  into: 2,
  suggested: 2,
  choices: [
    { id: 1, name: 'Films', kind: 'movie' },
    { id: 2, name: 'Kids Films', kind: 'movie' },
  ],
  how: 'renamed',
  why: null,
  stay: 0,
}

test('an old folder says where its files go and how', () => {
  assert.match(howText(folder), /^Its files go into Kids Films\. They are only renamed.*takes no room\. When nothing is left in the old folder, it goes/)
  assert.match(howText({ ...folder, how: 'copied', stay: 1 }), /They are copied: .*then the old one goes\. 1 title stays in the old folder all the same/)
  assert.match(
    howText({ ...folder, how: 'refused', why: 'AlphaReign cannot write there.' }),
    /cannot go into Kids Films\. AlphaReign cannot write there\. Make that possible/,
  )
  assert.match(howText({ ...folder, into: null, how: null }), /stay where they are/)
})

test('a library that is picked for an old folder asks for a new list', () => {
  assert.deepEqual(changedFolders([folder], {}), [])
  assert.deepEqual(changedFolders([folder], { 7: 2 }), [])
  assert.deepEqual(changedFolders([folder], { 7: null }), [folder])
  assert.deepEqual(changedFolders([folder], { 7: 1, 9: 1 }), [folder])
})

test('the room for copies is said, and when it does not fit', () => {
  const copies = { libraries: ['Films', 'Shows'], files: 3, bytes: 9 * GB, needs: 4 * GB, free: 5 * GB, fits: true }
  assert.match(copiesText(copies), /^3 files \(9(\.0)? GB\) are copied for Films, Shows\. That needs 4(\.0)? GB at most at one time, and 5(\.0)? GB are free/)
  assert.match(copiesText({ ...copies, free: GB, fits: false }), /only 1(\.0)? GB are free.* Go is refused/)
  assert.match(copiesText({ ...copies, free: null }), /cannot be measured/)
})

test('what just-in-time deletes is said before it is chosen', () => {
  assert.match(deletesText([2, GB]), /^With ours 2 files \(1(\.0)? GB\) would be deleted, as everybody who asked for them has watched them: not at once/)
  assert.match(deletesText([0, 0]), /^With ours nothing would be deleted now\. Later each other one goes/)
})
