import { useQuery } from '@tanstack/react-query'

import { api, type MediaKind, type SearchResult } from '@/lib/api'

/** Where the page of a search result is: in the catalogue when it is there, else the page from TMDB. */
export function resultLink(result: SearchResult): string | undefined {
  if (result.titleId) return `/titles/${result.titleId}`
  return result.tmdbId ? `/discover/${result.kind}/${result.tmdbId}` : undefined
}

/** The details of a title, fetched by its TMDB number and kept for an hour. */
export function useTitleDetail(kind: MediaKind, tmdbId: number | null) {
  return useQuery({
    queryKey: ['discover-title', kind, tmdbId],
    queryFn: () => api.discoverTitle(kind, tmdbId ?? 0),
    enabled: tmdbId !== null && tmdbId > 0,
    staleTime: 60 * 60 * 1000,
    retry: false,
  })
}
