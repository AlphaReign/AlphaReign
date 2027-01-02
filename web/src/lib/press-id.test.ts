import assert from 'node:assert/strict'
import { test } from 'node:test'
import { newId, pressing } from './press-id.ts'

test('a press keeps its id until it was answered, and another press has another', () => {
  let many = 0
  const press = pressing(() => `id-${++many}`)
  assert.equal(press.idFor([1, { libraryId: 2 }, []]), 'id-1')
  assert.equal(press.idFor([1, { libraryId: 2 }, []]), 'id-1', 'the answer was lost')
  assert.equal(press.idFor([1, { libraryId: 2 }, [7]]), 'id-2', 'something else was pressed')
  press.answered()
  assert.equal(press.idFor([1, { libraryId: 2 }, [7]]), 'id-3')
})

test('an id is as the server takes it', () => {
  assert.match(newId(), /^[0-9a-f]{32}$/)
  assert.notEqual(newId(), newId())
})
