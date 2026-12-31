import { useSearchParams } from 'react-router-dom'

import { PageHeader } from '@/components/page'
import { WatchLibrary } from '@/components/watch-library'
import { useChosenLibrary } from '@/hooks/use-chosen-library'

/** Only what is in the person's libraries, a child's profile too. What is not here is found in Discover. */
export function SearchPage({ child }: { child: boolean }) {
  // The library is chosen for this search only: Home and the Library page keep theirs.
  const { libraries } = useChosenLibrary({ videoOnly: true })
  const [params, setParams] = useSearchParams()
  const chosen = libraries.find((library) => library.folder === params.get('library')) ?? null
  return (
    <>
      <PageHeader title="Search" description={child ? undefined : 'Finds only what is in your libraries. Everything else is in Discover.'} />
      <WatchLibrary
        searching
        discover={!child}
        libraries={libraries}
        chosen={chosen}
        choose={(id) =>
          setParams(
            (before) => {
              const next = new URLSearchParams(before)
              const folder = libraries.find((library) => library.id === id)?.folder
              if (folder) next.set('library', folder)
              else next.delete('library')
              return next
            },
            { replace: true },
          )
        }
      />
    </>
  )
}
