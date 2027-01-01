// The home page for watching: what the person is in the middle of, what comes next, what came in
// lately, what they have not seen, and a row for each library. The server works the rows out for
// each person (docs/streaming/home.md); rows with nothing in them do not come.

import { useQuery } from '@tanstack/react-query'

import { HomeTileRow } from '@/components/home-tile'
import { LibrarySelector } from '@/components/library-selector'
import { useChosenLibrary } from '@/hooks/use-chosen-library'
import { EmptyState, PageHeader } from '@/components/page'
import { Skeleton } from '@/components/ui/skeleton'
import { api, type User } from '@/lib/api'
import { TvIcon } from 'lucide-react'

export function WatchHomePage({ user }: { user: User }) {
  const { libraries, chosen, choose } = useChosenLibrary({ videoOnly: true })
  const home = useQuery({ queryKey: ['watch-home', chosen?.id ?? null], queryFn: () => api.watchHome(chosen?.id) })
  const rows = home.data?.rows ?? []
  return (
    <>
      <PageHeader title={`Welcome, ${user.displayName ?? user.username}`} />
      <div className="mb-6">
        <LibrarySelector libraries={libraries} chosen={chosen} choose={choose} />
      </div>
      {home.isPending && <Skeleton className="h-64 w-full" />}
      {!home.isPending && rows.length === 0 && (
        <EmptyState icon={TvIcon} title="Nothing to watch yet">
          {chosen ? `Nothing in ${chosen.name} yet.` : 'Movies and series show here once their files are in a library.'}
        </EmptyState>
      )}
      {rows.map((row) => (
        <HomeTileRow key={row.id} heading={row.heading} tiles={row.tiles} />
      ))}
    </>
  )
}
