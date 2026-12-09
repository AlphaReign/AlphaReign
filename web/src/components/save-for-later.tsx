import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { BookmarkCheckIcon, BookmarkIcon, Loader2Icon } from 'lucide-react'
import { toast } from 'sonner'
import { MediaCard } from '@/components/media'
import { resultLink } from '@/components/title-extras'
import { Button } from '@/components/ui/button'
import { api, type SearchResult } from '@/lib/api'

type Saved = Pick<SearchResult, 'kind' | 'tmdbId' | 'name' | 'year' | 'posterPath'>

/** Keep a title in mind without asking for it: it goes on the person's own list and costs no disk. */
export function SaveForLater({ result }: { result: Saved }) {
  const queryClient = useQueryClient()
  const list = useQuery({ queryKey: ['watchlist'], queryFn: api.watchlist })
  const series = result.kind !== 'movie'
  const saved = (list.data?.saved ?? []).some((entry) => entry.tmdbId === result.tmdbId && (entry.kind !== 'movie') === series)
  const toggle = useMutation({
    mutationFn: () => (saved ? api.forgetSaved(result.kind, result.tmdbId ?? 0) : api.saveForLater(result)),
    onSuccess: () => {
      toast.success(saved ? 'Taken off your list' : 'Saved for later. It is on Home.')
      void queryClient.invalidateQueries({ queryKey: ['watchlist'] })
    },
    onError: (error) => toast.error(error.message),
  })
  if (!result.tmdbId) return null
  return (
    <Button variant="ghost" aria-pressed={saved} disabled={toggle.isPending || list.isPending} onClick={() => toggle.mutate()}>
      {toggle.isPending ? <Loader2Icon className="animate-spin" /> : saved ? <BookmarkCheckIcon /> : <BookmarkIcon />}
      {saved ? 'Saved for later' : 'Save for later'}
    </Button>
  )
}

/** The titles the person saved, on Home. A title that is on disk or on its way has left the list of things to remember. */
export function SavedShelf() {
  const list = useQuery({ queryKey: ['watchlist'], queryFn: api.watchlist })
  const saved = list.data?.saved ?? []
  if (saved.length === 0) return null
  return (
    <section className="mt-10">
      <h2 className="mb-4 text-lg font-medium">Saved for later</h2>
      <div className="-mx-1 flex gap-4 overflow-x-auto px-1 pb-2">
        {saved.map((result) => (
          <div key={`${result.kind}-${result.tmdbId}`} className="w-32 shrink-0 sm:w-36">
            <MediaCard name={result.name} year={result.year} posterPath={result.posterPath} state={result.state} to={resultLink(result)} />
          </div>
        ))}
      </div>
    </section>
  )
}
