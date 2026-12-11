import { useQuery } from '@tanstack/react-query'
import { useState } from 'react'
import { api, type Library, type LibraryKind } from '@/lib/api'
import { chooseLibrary, readRemembered, rememberedKey } from '@/lib/library-choice'

function remembered(kind: LibraryKind): number | null {
  try {
    return readRemembered(window.localStorage.getItem(rememberedKey(kind)))
  } catch {
    return null
  }
}

/**
 * The libraries a new title of this kind can go in, and the one that is chosen: the one picked
 * last time in this browser, else the default library of the kind, else the first.
 */
export function useLibraryChoice(kind: LibraryKind) {
  const libraries = useQuery({ queryKey: ['libraries'], queryFn: api.libraries, staleTime: 60_000 })
  const options: Library[] = (libraries.data?.libraries ?? []).filter((library) => library.kind === kind)
  const [picked, setPicked] = useState<number | null>(null)
  // A library that was removed meanwhile is not offered any more.
  const chosen = chooseLibrary(options, picked, remembered(kind))
  const setLibraryId = (id: number) => {
    setPicked(id)
    try {
      window.localStorage.setItem(rememberedKey(kind), String(id))
    } catch {
      // A browser that keeps nothing still uses the pick for now.
    }
  }
  return {
    options,
    /** Whether the libraries are known yet. */
    loaded: libraries.isSuccess,
    /** There is something to choose only when more than one library holds this kind. */
    hasChoice: options.length > 1,
    libraryId: chosen?.id,
    libraryName: chosen?.name,
    setLibraryId,
  }
}
