import assert from 'node:assert/strict'
import { test } from 'node:test'

import { mergePreferences } from './preferences.ts'

test('merges top-level fields and clears library when set to 0', () => {
  const base = { theme: 'dark' as const, library: 3, home: 'watch' as const }
  assert.deepEqual(mergePreferences(base, { library: 5 }), { theme: 'dark', library: 5, home: 'watch' })
  assert.deepEqual(mergePreferences(base, { library: 0 }), { theme: 'dark', home: 'watch' })
})

test('merges nested skip choices and libraryViews including null deletions', () => {
  const base = {
    skip: { intro: 'always' as const, recap: 'ask' as const },
    libraryViews: {
      all: { sort: 'added' as const },
      '2': { genre: 'Drama' },
    },
  }
  const merged = mergePreferences(base, {
    skip: { credits: 'never' },
    libraryViews: { '2': null, '5': { sort: 'year' } },
  })
  assert.deepEqual(merged, {
    skip: { intro: 'always', recap: 'ask', credits: 'never' },
    libraryViews: {
      all: { sort: 'added' },
      '5': { sort: 'year' },
    },
  })
})
