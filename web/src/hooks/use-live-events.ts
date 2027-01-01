import { type QueryClient, useQueryClient } from '@tanstack/react-query'
import { useEffect } from 'react'
import type { Download } from '@/lib/api'
import { serverBase } from '../lib/server.ts'
import { TAKEOVER_QUERIES } from '../lib/takeover-follow.ts'
import { NEW_VERSION_EVENT, SERVER_VERSION_KEY, isOtherVersion } from '../lib/version.ts'

// Keeps cached data fresh: the server sends one message per change and the
// matching queries are refetched. The browser reconnects by itself.
const QUERIES_BY_EVENT: Record<string, string[][]> = {
  job: [['jobs']],
  offline_downloads: [['device-downloads']],
  titles: [['titles'], ['title'], ['home'], ['watch-home'], ['title-play'], ['play-position'], ['watched'], ['search'], ['history'], ['releases']],
  history: [['history'], ['missing'], ['titles'], ['title']],
  notifications: [['notifications']],
  requests: [['requests'], ['home'], ['watch-home'], ['title-play'], ['history']],
  libraries: [['libraries'], ['home'], ['watch-home']],
  downloads: [['downloads'], ['blocklist']],
  blocklist: [['blocklist'], ['releases']],
  indexers: [['indexers'], ['home']],
  'quality-profiles': [['quality-profiles'], ['libraries']],
  'custom-formats': [['custom-formats']],
  'media-servers': [['media-servers'], ['home'], ['takeover'], ['takeover-players'], ['takeover-done']],
  'usenet-servers': [['usenet-servers'], ['home']],
  settings: [['settings'], ['me'], ['setup'], ['home'], ['watch-home']],
  users: [['users'], ['me'], ['devices']],
  playback: [['play-sessions'], ['watch-home'], ['home'], ['title-play'], ['play-position'], ['watched'], ['watch-history']],
  notices: [['notices']],
  problems: [['problems']],
  versions: [['versions'], ['conversion-profiles'], ['file-rules']],
  night_search: [['night-search'], ['missing']],
  file_rules: [['file-rules'], ['blocklist']],
  takeover: TAKEOVER_QUERIES,
  resync: [
    ['jobs'],
    ['settings'],
    ['me'],
    ['setup'],
    ['system-status'],
    ['titles'],
    ['title'],
    ['home'],
    ['watch-home'],
    ['title-play'],
    ['play-position'],
    ['watched'],
    ['play-sessions'],
    ['notices'],
    ['problems'],
    ['requests'],
    ['libraries'],
    ['downloads'],
    ['missing'],
    ['history'],
    ['blocklist'],
    ['versions'],
    ['night-search'],
    ['file-rules'],
    ...TAKEOVER_QUERIES,
  ],
}

/** How long refreshes asked for by events are gathered before they run. */
const GATHER_MS = 1500

/**
 * Refreshes asked for by events are gathered, and each query is refreshed once per round: a
 * busy download line sends several changes a second, and refreshing at each one kept the page
 * asking the server, and drawing its lists, over and over.
 */
const waiting = new Map<string, string[]>()
let round: ReturnType<typeof setTimeout> | null = null

export function refreshSoon(queryClient: QueryClient, queryKey: string[]) {
  waiting.set(JSON.stringify(queryKey), queryKey)
  if (round !== null) return
  round = setTimeout(() => {
    round = null
    const keys = [...waiting.values()]
    waiting.clear()
    for (const key of keys) void queryClient.invalidateQueries({ queryKey: key })
  }, GATHER_MS)
}

export function handle(queryClient: QueryClient, data: string) {
  try {
    const event = JSON.parse(data) as { type: string; data?: { id?: number; doneBytes?: number; speed?: number; version?: string } }
    if (event.type === 'hello') {
      const version = event.data?.version
      if (typeof version === 'string') queryClient.setQueryData(SERVER_VERSION_KEY, version)
      if (isOtherVersion(version, __AR_VERSION__)) {
        if (document.visibilityState === 'hidden') window.location.reload()
        else window.dispatchEvent(new CustomEvent(NEW_VERSION_EVENT, { detail: version }))
      }
      return
    }
    if (event.type === 'downloads' && event.data?.doneBytes !== undefined) {
      const { id, doneBytes, speed } = event.data
      queryClient.setQueryData<{ downloads: Download[] }>(
        ['downloads'],
        (old) => old && { downloads: old.downloads.map((d) => (d.id === id ? { ...d, doneBytes, speed: speed ?? null } : d)) },
      )
      return
    }
    for (const queryKey of QUERIES_BY_EVENT[event.type] ?? []) refreshSoon(queryClient, queryKey)
  } catch {
    // A message that is not JSON carries nothing we can use.
  }
}

/** What was missed while the tab had no stream is fetched again. */
export function resync(queryClient: QueryClient) {
  for (const queryKey of QUERIES_BY_EVENT.resync) void queryClient.invalidateQueries({ queryKey })
}

/**
 * One event stream for all tabs, through a shared worker: over plain http a browser has six
 * connections to a server for all its tabs, and each stream holds one. Where there is no shared
 * worker, a tab keeps its own stream only while it is in view.
 */
function connect(queryClient: QueryClient): () => void {
  const base = serverBase()
  if (typeof SharedWorker !== 'undefined') {
    try {
      const worker = new SharedWorker(new URL('../lib/events-worker.ts', import.meta.url), {
        type: 'module',
        name: `alphareign-events${base ? `:${base}` : ''}`,
      })
      worker.port.onmessage = (message) => handle(queryClient, String(message.data))
      worker.port.start()
      worker.port.postMessage({ type: 'join', base })
      const leave = () => worker.port.postMessage({ type: 'leave' })
      const back = (event: PageTransitionEvent) => {
        if (event.persisted) {
          worker.port.postMessage({ type: 'join', base })
          resync(queryClient)
        }
      }
      window.addEventListener('pagehide', leave)
      window.addEventListener('pageshow', back)
      return () => {
        leave()
        window.removeEventListener('pagehide', leave)
        window.removeEventListener('pageshow', back)
        worker.port.close()
      }
    } catch {
      // Fall through to a stream of the tab's own.
    }
  }
  let source: EventSource | null = null
  let retryTimer: ReturnType<typeof setTimeout> | null = null
  let backoffMs = 2000
  const clearRetry = () => {
    if (retryTimer !== null) {
      clearTimeout(retryTimer)
      retryTimer = null
    }
  }
  const openStream = () => {
    clearRetry()
    source?.close()
    source = new EventSource(`${base}/api/v1/events`)
    source.onopen = () => {
      backoffMs = 2000
    }
    source.onmessage = (message) => handle(queryClient, message.data)
    source.onerror = () => {
      if (source && source.readyState === EventSource.CLOSED) {
        source.close()
        source = null
        if (document.visibilityState === 'visible') {
          const wait = backoffMs
          backoffMs = Math.min(backoffMs * 2, 30_000)
          retryTimer = setTimeout(() => {
            if (document.visibilityState === 'visible' && source === null) {
              openStream()
              resync(queryClient)
            }
          }, wait)
        }
      }
    }
  }
  const follow = () => {
    if (document.visibilityState === 'visible' && source === null) {
      openStream()
      resync(queryClient)
    } else if (document.visibilityState !== 'visible') {
      clearRetry()
      if (source !== null) {
        source.close()
        source = null
      }
    }
  }
  follow()
  document.addEventListener('visibilitychange', follow)
  return () => {
    document.removeEventListener('visibilitychange', follow)
    clearRetry()
    source?.close()
  }
}

export function useLiveEvents(enabled: boolean) {
  const queryClient = useQueryClient()
  useEffect(() => {
    if (!enabled) return
    return connect(queryClient)
  }, [enabled, queryClient])
}
