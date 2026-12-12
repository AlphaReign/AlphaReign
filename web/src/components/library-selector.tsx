import { EyeOffIcon } from 'lucide-react'
import type { ReactNode } from 'react'

import { Button } from '@/components/ui/button'
import type { Library } from '@/lib/api'

/**
 * "All libraries" and one button per library the person may see. A library switched off in My
 * settings has a crossed-out eye: it is not part of All libraries, but opens when chosen.
 */
export function LibrarySelector({
  libraries,
  chosen,
  choose,
  count,
}: {
  libraries: Library[]
  chosen: Library | null
  choose: (id: number | null) => void
  /** A number shown beside each library, such as its titles. */
  count?: (library: Library) => ReactNode
}) {
  if (libraries.length < 2) return null
  return (
    <div role="group" aria-label="Show one library" className="flex flex-wrap gap-1">
      <Button size="sm" variant={chosen === null ? 'secondary' : 'ghost'} aria-pressed={chosen === null} onClick={() => choose(null)}>
        All libraries
      </Button>
      {libraries.map((library) => (
        <Button
          key={library.id}
          size="sm"
          variant={chosen?.id === library.id ? 'secondary' : 'ghost'}
          aria-pressed={chosen?.id === library.id}
          title={library.shownInAll === false ? 'Not part of All libraries (My settings): shown only when chosen' : undefined}
          onClick={() => choose(library.id)}
        >
          {library.shownInAll === false && <EyeOffIcon aria-label="left out of All libraries" className="size-3.5 text-muted-foreground" />}
          {library.name}
          {count && <span className="text-xs text-muted-foreground">{count(library)}</span>}
        </Button>
      ))}
    </div>
  )
}
