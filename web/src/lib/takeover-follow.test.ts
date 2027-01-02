import assert from 'node:assert/strict'
import { test } from 'node:test'
import { QueryClient, QueryObserver } from '@tanstack/react-query'
import { handle, resync } from '../hooks/use-live-events.ts'
import { followTakeover } from './takeover-follow.ts'
import { isAtWork } from './takeover-go.ts'

type Answers = Record<string, unknown>

const nothing: Answers = {
  takeover: { run: null },
  'takeover-list': { list: null, newest: null, waits: false, outdated: false },
  'takeover-go': { goes: [], waiting: [] },
  'takeover-go-check': { ahead: { titles: 0 }, apps: [] },
  'takeover-players': { players: [] },
  'takeover-done': { state: 'none' },
  'takeover-list-titles': { titles: [] },
  'import-sources': { sources: [] },
}

const soon = () => new Promise((resolve) => setTimeout(resolve, 20))

/** The page with all its cards open, and a server whose answers the test changes. */
async function page(answers: Answers = nothing) {
  // As in the app: what was asked just now is not asked again by itself.
  const client = new QueryClient({ defaultOptions: { queries: { retry: false, staleTime: 10_000 } } })
  const server = { ...answers }
  const asked: string[] = []
  const shown: Answers = {}
  const stop = followTakeover(client)
  const card = (key: string) => {
    const queryFn = async () => {
      asked.push(key)
      const answer = server[key]
      if (key === 'takeover-go-check') await new Promise((resolve) => setTimeout(resolve, 5))
      return answer
    }
    return new QueryObserver(client, { queryKey: [key], queryFn }).subscribe((result) => (shown[key] = result.data))
  }
  const cards = Object.keys(nothing)
    .filter((key) => key !== 'takeover-go-check')
    .map(card)
  // The card with the button is only there while nothing goes on and no list is made.
  let press: (() => void) | null = null
  const draw = () => {
    const { goes } = (shown['takeover-go'] ?? { goes: [] }) as { goes: Parameters<typeof isAtWork>[0][] }
    const making = (shown['takeover-list'] as { newest?: { state: string } | null } | undefined)?.newest?.state === 'making'
    const hidden = making || goes.some((go) => go?.state === 'paused' || isAtWork(go))
    if (hidden && press) {
      press()
      press = null
      delete shown['takeover-go-check']
    } else if (!hidden && !press) press = card('takeover-go-check')
  }
  // It is drawn a moment after the answer came, as the page does it.
  const drawing = client.getQueryCache().subscribe(() => setTimeout(draw, 0))
  draw()
  await soon()
  asked.length = 0
  return {
    client,
    server,
    shown,
    asked,
    /** One card asks by itself, as it does while something goes on. */
    asks: async (key: string) => {
      await client.refetchQueries({ queryKey: [key] })
      await soon()
    },
    close: () => {
      drawing()
      press?.()
      for (const leave of cards) leave()
      stop()
      client.clear()
    },
  }
}

const imported = { goes: [], waiting: [{ id: 1, name: 'Films', titles: 3 }] }
const run = (state: string) => ({ run: { id: 1, state } })
const list = (id: number, state = 'ready') =>
  state === 'ready'
    ? { list: { id }, newest: null, waits: true, outdated: false }
    : { list: id > 1 ? { id: id - 1 } : null, newest: { id, state }, waits: true, outdated: false }
const go = (state: string, titles: Record<string, number>, waiting = 0) => ({
  goes: [{ id: 1, state, titles }],
  waiting: waiting > 0 ? [{ id: 1, name: 'Films', titles: waiting }] : [],
})

test('the cards for the Go and for what is left come by themselves when the first import ends', async () => {
  const p = await page()
  p.server.takeover = run('importing')
  await p.asks('takeover')
  p.server.takeover = run('done')
  p.server['takeover-go'] = imported
  p.server['takeover-done'] = { state: 'almost' }
  p.server['takeover-list'] = { list: null, newest: null, waits: true, outdated: false }
  await p.asks('takeover')
  assert.deepEqual(p.shown['takeover-go'], imported)
  assert.deepEqual(p.shown['takeover-done'], { state: 'almost' })
  assert.equal((p.shown['takeover-list'] as { waits: boolean }).waits, true)
  p.close()
})

test('a list that gets ready, or takes the place of an old one, is known to the others', async () => {
  for (const id of [1, 2]) {
    const p = await page({ ...nothing, 'takeover-list': list(id, 'making') })
    p.server['takeover-list'] = list(id)
    p.server['takeover-go'] = imported
    p.server['takeover-go-check'] = { ahead: { titles: 3 }, apps: [] }
    p.server['takeover-done'] = { state: 'almost' }
    await p.asks('takeover-list')
    for (const key of ['takeover-go', 'takeover-go-check', 'takeover-done']) assert.deepEqual(p.shown[key], p.server[key], `${id} ${key}`)
    p.close()
  }
})

test('the end of a Go and of an undo are known to the others, also when nobody saw them at work', async () => {
  const steps = [go('going', { waits: 2, done: 1 }, 2), go('done', { done: 3 }), go('done', { done: 2, undone: 1 }, 1)]
  const p = await page({ ...nothing, 'takeover-go': imported })
  for (const [n, step] of steps.entries()) {
    p.server['takeover-go'] = step
    p.server['takeover-go-check'] = { ahead: { titles: n }, apps: [] }
    p.server['takeover-list-titles'] = { titles: [n] }
    p.server['takeover-done'] = { state: n === 1 ? 'done' : 'almost', n }
    await p.asks('takeover-go')
    // Its card is not there while it is at work.
    if (n === 0) assert.ok(!('takeover-go-check' in p.shown))
    for (const key of [...(n > 0 ? ['takeover-go-check'] : []), 'takeover-list-titles', 'takeover-done'])
      assert.deepEqual(p.shown[key], p.server[key], `${n} ${key}`)
  }
  p.close()
})

test('the old apps are not asked at every title of a Go', async () => {
  const p = await page({ ...nothing, 'takeover-go': go('going', { waits: 9 }, 9) })
  for (let done = 1; done < 9; done++) {
    p.server['takeover-go'] = go('going', { waits: 9 - done, done }, 9 - done)
    await p.asks('takeover-go')
  }
  assert.ok(!p.asked.includes('takeover-go-check'), p.asked.join())
  p.close()
})

test('the old apps are asked once after each Go, undo and list, and the old numbers are gone meanwhile', async () => {
  const p = await page({ ...nothing, 'takeover-go': imported, 'takeover-list': list(1), 'takeover-go-check': { ahead: { titles: 3 }, apps: [] } })
  const many = () => p.asked.filter((key) => key === 'takeover-go-check').length
  const steps: [string, string, unknown, number][] = [
    ['Go begins', 'takeover-go', go('going', { waits: 1 }, 3), 0],
    ['Go ends', 'takeover-go', go('done', { done: 1 }, 2), 1],
    ['an undo begins', 'takeover-go', go('done', { undoing: 1 }, 2), 0],
    ['it ends', 'takeover-go', go('done', { undone: 1 }, 3), 1],
    ['an undo nobody saw at work', 'takeover-go', go('done', { undone: 1 }, 4), 1],
    ['a list begins', 'takeover-list', list(2, 'making'), 0],
    ['it is ready', 'takeover-list', list(2), 1],
  ]
  for (const [what, key, answer, asked] of steps) {
    p.asked.length = 0
    p.server[key] = answer
    p.server['takeover-go-check'] = { ahead: { titles: what }, apps: [] }
    await p.client.refetchQueries({ queryKey: [key] })
    assert.notDeepEqual(p.shown['takeover-go-check'], { ahead: { titles: 3 }, apps: [] }, what)
    await soon()
    // The message of the server comes a moment later, and says nothing new.
    await p.asks('takeover-go')
    await p.asks('takeover-list')
    assert.equal(many(), asked, what)
    if (asked) assert.deepEqual(p.shown['takeover-go-check'], p.server['takeover-go-check'], what)
  }
  p.close()
})

test('an app that is connected below can be chosen above', async () => {
  const p = await page()
  p.server['import-sources'] = { sources: [{ id: 4 }] }
  p.server.takeover = { run: null, apps: [{ id: 4 }] }
  await p.asks('import-sources')
  assert.deepEqual(p.shown.takeover, p.server.takeover)
  p.close()
})

test('what was done in another window, or by an app, comes with the message of the server', async (t) => {
  for (const how of ['message', 'the line was cut']) {
    const p = await page()
    p.server.takeover = run('done')
    p.server['takeover-list'] = list(1)
    p.server['takeover-go'] = imported
    p.server['takeover-go-check'] = { ahead: { titles: 3 }, apps: [] }
    p.server['takeover-done'] = { state: 'almost' }
    if (how === 'message') {
      t.mock.timers.enable({ apis: ['setTimeout'] })
      handle(p.client, '{"type":"takeover","data":{}}')
      t.mock.timers.tick(1500)
      t.mock.timers.reset()
    } else resync(p.client)
    await soon()
    await soon()
    assert.deepEqual(p.shown, p.server, how)
    p.close()
  }
})
