import assert from 'node:assert/strict'
import { test } from 'node:test'
import { toJustInTime } from './to-just-in-time.ts'

test('only the change from keeping files to just-in-time asks, and says what goes', () => {
  const library = { name: 'Made Up Shows', retention: 'keep' as const, titleCount: 12 }
  const asked = toJustInTime(library, 'jit') ?? ''
  assert.match(asked, /^Change Made Up Shows to just-in-time\?/)
  assert.match(asked, /It has 12 titles\. A file is then deleted from the disk after everyone who asked for it has watched it\./)
  assert.match(asked, /files that were watched before/)
  assert.match(toJustInTime({ ...library, titleCount: 1 }, 'jit') ?? '', /It has 1 title\./)
  assert.equal(toJustInTime(library, 'keep'), null)
  assert.equal(toJustInTime({ ...library, retention: 'jit' }, 'keep'), null)
  assert.equal(toJustInTime({ ...library, retention: 'jit' }, 'jit'), null)
})
