import { useQuery } from '@tanstack/react-query'
import { useState } from 'react'
import { api, type Library, type LibraryKind } from '@/lib/api'

/**
 * The libraries a new title of this kind can go in, and the one that is chosen.
 * The default library of the kind is chosen until the person picks another.
 */
export function useLibraryChoice(kind: LibraryKind) {
  const libraries = useQuery({ queryKey: ['libraries'], queryFn: api.libraries, staleTime: 60_000 })
  const options: Library[] = (libraries.data?.libraries ?? []).filter((library) => library.kind === kind)
  const [picked, setPicked] = useState<number | null>(null)
  // A library that was removed meanwhile is not offered any more.
  const chosen = options.find((library) => library.id === picked) ?? options.find((library) => library.isDefault) ?? options[0]
  return {
    options,
    /** There is something to choose only when more than one library holds this kind. */
    hasChoice: options.length > 1,
    libraryId: chosen?.id,
    setLibraryId: setPicked,
  }
}
