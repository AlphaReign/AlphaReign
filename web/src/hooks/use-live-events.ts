import { useQueryClient } from '@tanstack/react-query'
import { useEffect } from 'react'
import type { Download } from '@/lib/api'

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

export function useLiveEvents(enabled: boolean) {
  const queryClient = useQueryClient()
  useEffect(() => {
    if (!enabled) return
    const source = new EventSource('/api/v1/events')
    source.onmessage = (message) => {
      try {
        const event = JSON.parse(message.data) as { type: string; data?: { id?: number; doneBytes?: number; speed?: number } }
        // Progress arrives every second: update the cached row instead of asking the server again.
        if (event.type === 'downloads' && event.data?.doneBytes !== undefined) {
          const { id, doneBytes, speed } = event.data
          queryClient.setQueryData<{ downloads: Download[] }>(
            ['downloads'],
            (old) => old && { downloads: old.downloads.map((d) => (d.id === id ? { ...d, doneBytes, speed: speed ?? null } : d)) },
          )
          return
        }
        for (const queryKey of QUERIES_BY_EVENT[event.type] ?? []) {
          void queryClient.invalidateQueries({ queryKey })
        }
      } catch {
        // A message that is not JSON carries nothing we can use.
      }
    }
    return () => source.close()
  }, [enabled, queryClient])
}
