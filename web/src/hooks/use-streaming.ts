import { useQuery } from '@tanstack/react-query'

import { ApiError, api, type User } from '@/lib/api'

export interface SessionMe {
  user: User | null
  streaming: boolean
}

export async function fetchSessionMe(): Promise<SessionMe> {
  try {
    const res = await api.me()
    return { user: { ...res.user, child: Boolean(res.profile) }, streaming: res.streaming === true }
  } catch (error) {
    if (error instanceof ApiError && error.status === 401) return { user: null, streaming: false }
    throw error
  }
}

/** Whether watching in AlphaReign is switched on (Settings, Streaming), sharing the single `/auth/me` query. */
export function useStreaming(): boolean {
  const { data } = useQuery({ queryKey: ['me'], queryFn: fetchSessionMe })
  return data?.streaming === true
}
