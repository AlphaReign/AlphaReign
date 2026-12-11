import { useQuery } from '@tanstack/react-query'

import { api } from '@/lib/api'

/** Whether watching in AlphaReign is switched on (Settings, Streaming). */
export function useStreaming(): boolean {
  const { data } = useQuery({ queryKey: ['streaming-on'], queryFn: async () => (await api.me()).streaming === true, staleTime: 60_000 })
  return data === true
}
