import { type QueryClient, useQueryClient } from '@tanstack/react-query'
import { useEffect } from 'react'
import type { Download } from '@/lib/api'
import { NEW_VERSION_EVENT, SERVER_VERSION_KEY, isOtherVersion } from '../lib/version.ts'

// Keeps cached data fresh: the server sends one message per change and the
// matching queries are refetched. The browser reconnects by itself.
const QUERIES_BY_EVENT: Record<string, string[][]> = {
  job: [['jobs']],
  titles: [['titles'], ['title'], ['home'], ['search'], ['history'], ['releases']],
  requests: [['requests'], ['home'], ['history']],
  libraries: [['libraries'], ['home']],
  downloads: [['downloads'], ['blocklist']],
  blocklist: [['blocklist'], ['releases']],
  indexers: [['indexers'], ['home']],
  'quality-profiles': [['quality-profiles'], ['libraries']],
  'custom-formats': [['custom-formats']],
  'media-servers': [['media-servers'], ['home']],
  'usenet-servers': [['usenet-servers'], ['home']],
  settings: [['settings']],
  users: [['users']],
  resync: [['jobs'], ['settings'], ['system-status'], ['titles'], ['title'], ['home'], ['requests'], ['libraries']],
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

function handle(queryClient: QueryClient, data: string) {
  try {
    const event = JSON.parse(data) as { type: string; data?: { id?: number; doneBytes?: number; speed?: number; version?: string } }
    // The server says its version first. A page built for another one is out of date: a tab out
    // of view reloads itself, one in view asks to.
    if (event.type === 'hello') {
      const version = event.data?.version
      // Kept for the left menu, which shows the version that is running, not the one the page was built for.
      if (typeof version === 'string') queryClient.setQueryData(SERVER_VERSION_KEY, version)
      if (isOtherVersion(version, __AR_VERSION__)) {
        if (document.visibilityState === 'hidden') window.location.reload()
        else window.dispatchEvent(new CustomEvent(NEW_VERSION_EVENT, { detail: version }))
      }
      return
    }
    // Progress arrives every second: update the cached row instead of asking the server again.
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
function resync(queryClient: QueryClient) {
  for (const queryKey of QUERIES_BY_EVENT.resync) void queryClient.invalidateQueries({ queryKey })
}

/**
 * One event stream for all tabs, through a shared worker: over plain http a browser has six
 * connections to a server for all its tabs, and each stream holds one. Where there is no shared
 * worker, a tab keeps its own stream only while it is in view.
 */
function connect(queryClient: QueryClient): () => void {
  if (typeof SharedWorker !== 'undefined') {
    try {
      const worker = new SharedWorker(new URL('../lib/events-worker.ts', import.meta.url), { type: 'module', name: 'alphareign-events' })
      worker.port.onmessage = (message) => handle(queryClient, String(message.data))
      worker.port.start()
      const leave = () => worker.port.postMessage('leave')
      // A page kept by the browser for Back and Forward comes back.
      const back = (event: PageTransitionEvent) => {
        if (event.persisted) {
          worker.port.postMessage('join')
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
  const follow = () => {
    if (document.visibilityState === 'visible' && source === null) {
      source = new EventSource('/api/v1/events')
      source.onmessage = (message) => handle(queryClient, message.data)
      resync(queryClient)
    } else if (document.visibilityState !== 'visible' && source !== null) {
      source.close()
      source = null
    }
  }
  follow()
  document.addEventListener('visibilitychange', follow)
  return () => {
    document.removeEventListener('visibilitychange', follow)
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
