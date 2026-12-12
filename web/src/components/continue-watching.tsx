import { useQuery } from '@tanstack/react-query'

import { HomeTileRow } from '@/components/home-tile'
import { api } from '@/lib/api'

/**
 * Continue watching on the server's home: the same row as on the watch home, for the library
 * chosen there (null: all libraries, without the ones switched off in My settings).
 */
export function ContinueWatching({ library }: { library: number | null }) {
  const { data } = useQuery({ queryKey: ['watch-home', library], queryFn: () => api.watchHome(library) })
  const row = data?.rows.find((r) => r.id === 'continue')
  return row ? <HomeTileRow heading={row.heading} tiles={row.tiles} /> : null
}
