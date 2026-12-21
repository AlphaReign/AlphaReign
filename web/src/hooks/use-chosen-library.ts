import { useQuery } from '@tanstack/react-query'

import { useSavePreferences } from '@/hooks/use-preferences'
import { api, type Library } from '@/lib/api'

/**
 * The library chosen on Home and on the Library page: kept on the person's account, so the same
 * choice follows them to every device, as their other choices do. Null is "All libraries", which
 * leaves out the libraries they switched off in My settings. A library they can no longer see
 * falls back to all.
 */
export function useChosenLibrary(options?: { videoOnly?: boolean }): {
  libraries: Library[]
  chosen: Library | null
  choose: (id: number | null) => void
} {
  const libraryList = useQuery({ queryKey: ['libraries'], queryFn: api.libraries, staleTime: 60_000 })
  const preferences = useQuery({ queryKey: ['preferences'], queryFn: api.preferences, staleTime: Infinity })
  const save = useSavePreferences()
  const all = libraryList.data?.libraries ?? []
  const libraries = options?.videoOnly ? all.filter((l) => l.kind !== 'music') : all
  const remembered = preferences.data?.preferences.library
  const chosen = libraries.find((l) => l.id === remembered) ?? null
  return {
    libraries,
    chosen,
    choose: (id) => save.mutate({ library: id ?? 0 }),
  }
}
