// The home page for watching: what the person is in the middle of, what comes next, what came in
// lately, what they have not seen, and a row for each library. The server works the rows out for
// each person (docs/streaming/home.md); rows with nothing in them do not come.

import { useQuery } from '@tanstack/react-query'

import { HomeTileRow } from '@/components/home-tile'
import { EmptyState, PageHeader } from '@/components/page'
import { Skeleton } from '@/components/ui/skeleton'
import { api, type User } from '@/lib/api'
import { TvIcon } from 'lucide-react'

export function WatchHomePage({ user }: { user: User }) {
  const home = useQuery({ queryKey: ['watch-home'], queryFn: api.watchHome })
  const rows = home.data?.rows ?? []
  return (
    <>
      <PageHeader title={`Welcome, ${user.displayName ?? user.username}`} />
      {home.isPending && <Skeleton className="h-64 w-full" />}
      {!home.isPending && rows.length === 0 && (
        <EmptyState icon={TvIcon} title="Nothing to watch yet">
          Films and series show here once their files are in a library.
        </EmptyState>
      )}
      {rows.map((row) => (
        <HomeTileRow key={row.id} heading={row.heading} tiles={row.tiles} />
      ))}
    </>
  )
}
