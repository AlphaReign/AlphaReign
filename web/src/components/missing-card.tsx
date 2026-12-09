import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { Loader2Icon, SearchIcon } from 'lucide-react'
import { Link } from 'react-router-dom'
import { toast } from 'sonner'
import { StateBadge } from '@/components/media'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { Skeleton } from '@/components/ui/skeleton'
import { api, type MissingItem } from '@/lib/api'
import { formatRelative } from '@/lib/format'

function label(item: MissingItem): string {
  if (item.kind === 'episode' && item.season !== null && item.episode !== null) {
    const number = `S${String(item.season).padStart(2, '0')}E${String(item.episode).padStart(2, '0')}`
    return item.name ? `${number} · ${item.name}` : number
  }
  return item.kind === 'album' ? (item.name ?? 'Album') : 'Movie'
}

/** Everything AlphaReign is looking for and does not have, with a button to search again now. */
export function MissingCard() {
  const queryClient = useQueryClient()
  const missing = useQuery({ queryKey: ['missing'], queryFn: api.missing, refetchInterval: 30_000 })
  const search = useMutation({
    mutationFn: async (items: MissingItem[]) => {
      for (const item of items) await api.searchItem(item.itemId)
      return items.length
    },
    onSuccess: (count) => {
      toast.success(count === 1 ? 'Searching again' : `Searching again for ${count}`)
      for (const queryKey of [['missing'], ['jobs']]) void queryClient.invalidateQueries({ queryKey })
    },
    onError: (error) => toast.error(error.message),
  })
  const items = missing.data?.items ?? []
  return (
    <Card className="mb-6 bg-card/60 backdrop-blur">
      <CardHeader className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <CardTitle>Missing</CardTitle>
          <CardDescription>What was asked for and has no file yet. AlphaReign searches again by itself, less and less often as time passes.</CardDescription>
        </div>
        {items.length > 1 && (
          <Button variant="outline" size="sm" disabled={search.isPending} onClick={() => search.mutate(items.slice(0, 50))}>
            {search.isPending ? <Loader2Icon className="animate-spin" /> : <SearchIcon />} Search again for {items.length > 50 ? 'the first 50' : 'all'}
          </Button>
        )}
      </CardHeader>
      <CardContent>
        {missing.isPending && <Skeleton className="h-24 w-full" />}
        {missing.isError && <p className="text-sm text-destructive">Could not load the list: {missing.error.message}</p>}
        {missing.data && items.length === 0 && <p className="text-sm text-muted-foreground">Nothing is missing.</p>}
        {items.length > 0 && (
          <ul className="divide-y divide-border/60">
            {items.map((item) => (
              <li key={item.itemId} className="flex flex-wrap items-center gap-3 py-3 text-sm">
                <div className="min-w-0 flex-1">
                  <Link to={`/titles/${item.titleId}`} className="font-medium hover:underline">
                    {item.titleName}
                  </Link>
                  <p className="truncate text-muted-foreground">{label(item)}</p>
                  {item.detail && <p className="truncate text-xs text-muted-foreground">{item.detail}</p>}
                </div>
                <span className="shrink-0 text-xs text-muted-foreground">{formatRelative(item.since)}</span>
                <StateBadge state={item.state} className="shrink-0" />
                <Button
                  variant="ghost"
                  size="icon-sm"
                  aria-label={`Search again for ${item.titleName} ${label(item)}`}
                  title="Search again now"
                  disabled={search.isPending}
                  onClick={() => search.mutate([item])}
                >
                  <SearchIcon />
                </Button>
              </li>
            ))}
          </ul>
        )}
      </CardContent>
    </Card>
  )
}
