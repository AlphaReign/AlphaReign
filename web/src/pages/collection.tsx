import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { ArrowLeftIcon, Loader2Icon, PlusIcon, SearchXIcon } from 'lucide-react'
import { useNavigate, useParams } from 'react-router-dom'
import { toast } from 'sonner'
import { MediaCard, MediaGrid, Poster } from '@/components/media'
import { LibrarySelect } from '@/components/library-select'
import { EmptyState } from '@/components/page'
import { resultLink } from '@/lib/title-utils'
import { Button } from '@/components/ui/button'
import { Skeleton } from '@/components/ui/skeleton'
import { useLibraryChoice } from '@/hooks/use-library-choice'
import { api, imageUrl } from '@/lib/api'

/** Movies that belong together, such as a trilogy, with one button to request all of them. */
export function CollectionPage() {
  const id = Number(useParams().id)
  const navigate = useNavigate()
  const queryClient = useQueryClient()
  // With several movie libraries (Movies and Kids Movies), the person says where the movies go.
  const library = useLibraryChoice('movie')
  const query = useQuery({ queryKey: ['collection', id], queryFn: () => api.collection(id), enabled: Number.isInteger(id), retry: false })
  const requestAll = useMutation({
    mutationFn: () => api.requestCollection(id, library.libraryId),
    onSuccess: ({ requested, stopped }) => {
      if (stopped) toast.error(`${requested} requested, then: ${stopped}`)
      else toast.success(requested === 0 ? 'There was nothing left to request.' : `Requested ${requested} ${requested === 1 ? 'movie' : 'movies'}`)
      for (const queryKey of [['collection'], ['titles'], ['requests'], ['home'], ['watch-home'], ['search']])
        void queryClient.invalidateQueries({ queryKey })
    },
    onError: (error) => toast.error(error.message),
  })

  if (query.isPending) return <Skeleton className="h-64 w-full rounded-xl" />
  if (query.isError) {
    return (
      <EmptyState icon={SearchXIcon} title="This collection could not be loaded">
        {query.error.message}
      </EmptyState>
    )
  }
  const collection = query.data
  const backdrop = imageUrl(collection.backdropPath, 'w1280')
  // What is on disk, on its way or already asked for needs no request.
  const open = collection.movies.filter((movie) => movie.state === null || ['not_on_disk', 'deleted', 'unavailable'].includes(movie.state))
  const here = collection.movies.filter((movie) => movie.state === 'on_disk' || movie.state === 'watched').length

  return (
    <article className="relative isolate">
      {backdrop && (
        <div className="pointer-events-none absolute -inset-x-4 -top-4 -z-10 h-96 overflow-hidden md:-top-6 lg:-inset-x-6" aria-hidden>
          <img src={backdrop} alt="" className="size-full object-cover opacity-25" />
          <div className="absolute inset-0 bg-gradient-to-b from-background/20 via-background/70 to-background" />
        </div>
      )}
      <Button variant="ghost" size="sm" className="-ml-2 mb-6" onClick={() => navigate(-1)}>
        <ArrowLeftIcon /> Back
      </Button>
      <div className="grid gap-8 md:grid-cols-[14rem_1fr]">
        <Poster path={collection.posterPath} name={collection.name} className="max-w-36 shadow-2xl shadow-black/40 md:max-w-56" />
        <div className="min-w-0">
          <h1 className="text-3xl font-semibold tracking-tight sm:text-4xl">{collection.name}</h1>
          <p className="mt-2 text-sm text-muted-foreground">
            {collection.movies.length} {collection.movies.length === 1 ? 'movie' : 'movies'}, {here} on disk
          </p>
          <div className="mt-6 rounded-xl border border-border/60 bg-card/60 p-4 backdrop-blur">
            <div className="flex flex-wrap items-center gap-3">
              {library.hasChoice && open.length > 0 && (
                <LibrarySelect
                  label="Library for the movies of this collection"
                  options={library.options}
                  value={library.libraryId}
                  onChange={library.setLibraryId}
                  disabled={requestAll.isPending}
                  className="w-48"
                />
              )}
              <Button disabled={requestAll.isPending || open.length === 0} onClick={() => requestAll.mutate()}>
                {requestAll.isPending ? <Loader2Icon className="animate-spin" /> : <PlusIcon />}
                {open.length === 0 ? 'Nothing left to request' : `Request all ${open.length} that are not here`}
              </Button>
              <span className="text-sm text-muted-foreground">A movie that is not out yet waits for the day it comes out.</span>
            </div>
          </div>
          {collection.overview && <p className="mt-6 max-w-3xl text-pretty leading-relaxed text-muted-foreground">{collection.overview}</p>}
        </div>
      </div>
      <h2 className="mb-4 mt-10 text-lg font-semibold tracking-tight">Movies</h2>
      <MediaGrid>
        {collection.movies.map((movie) => (
          <MediaCard key={movie.tmdbId} name={movie.name} year={movie.year} posterPath={movie.posterPath} state={movie.state} to={resultLink(movie)} />
        ))}
      </MediaGrid>
    </article>
  )
}
