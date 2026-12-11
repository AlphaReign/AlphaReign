import { useMutation, useQuery } from '@tanstack/react-query'
import { CheckIcon, Loader2Icon, PlusIcon } from 'lucide-react'
import { useState } from 'react'
import { Link } from 'react-router-dom'
import { toast } from 'sonner'
import { LibrarySelect } from '@/components/library-select'
import { Button } from '@/components/ui/button'
import { useLibraryChoice } from '@/hooks/use-library-choice'
import { api, type AnidbResult } from '@/lib/api'

function Row({ result, isAdmin, libraryId, canAdd }: { result: AnidbResult; isAdmin: boolean; libraryId?: number; canAdd: boolean }) {
  const [job, setJob] = useState<number | null>(null)
  const [library, setLibrary] = useState<string | null>(null)
  const add = useMutation({
    mutationFn: (request: boolean) => api.addAnidb(result.aid, { request, libraryId }),
    onSuccess: ({ jobId, library }) => {
      setJob(jobId)
      setLibrary(library)
      toast.success(`${result.english ?? result.name} is being added to ${library}. It can take a minute.`)
    },
    onError: (error) => toast.error(error.message),
  })
  // The row follows the add until it is done or refused, so "Being added" never stays when it failed.
  const progress = useQuery({
    queryKey: ['anidb-added', job],
    queryFn: () => api.anidbAdded(job as number),
    enabled: job !== null,
    refetchInterval: (query) => (query.state.data?.state === 'adding' || query.state.data === undefined ? 2000 : false),
    retry: false,
  })
  const outcome = job === null ? undefined : progress.data
  const titleId = result.titleId ?? (outcome?.state === 'added' ? outcome.titleId : null)
  return (
    <li className="flex flex-wrap items-center justify-between gap-3 py-3">
      <div className="min-w-0">
        <p className="truncate font-medium">{result.english ?? result.name}</p>
        <p className="truncate text-xs text-muted-foreground">
          {result.english ? `${result.name} · ` : ''}
          <a className="underline-offset-2 hover:underline" href={`https://anidb.net/anime/${result.aid}`} target="_blank" rel="noreferrer">
            AniDB {result.aid}
          </a>
        </p>
        {outcome?.state === 'failed' && <p className="mt-1 text-xs text-destructive">Not added: {outcome.reason}</p>}
        {progress.isError && <p className="mt-1 text-xs text-destructive">How the add went is not known: {progress.error.message}</p>}
      </div>
      {titleId ? (
        <Button variant="outline" size="sm" render={<Link to={`/titles/${titleId}`} />}>
          {result.titleId ? (
            'In the library'
          ) : (
            <>
              <CheckIcon /> {library ? `Added to ${library}, open` : 'Added, open'}
            </>
          )}
        </Button>
      ) : job !== null && outcome?.state !== 'failed' && !progress.isError ? (
        <span className="flex items-center gap-1.5 text-sm text-muted-foreground">
          <Loader2Icon className="size-4 animate-spin" /> {library ? `Being added to ${library}` : 'Being added'}
        </span>
      ) : (
        <div className="flex gap-2">
          <Button size="sm" disabled={add.isPending || !canAdd} onClick={() => add.mutate(true)}>
            {add.isPending ? <Loader2Icon className="animate-spin" /> : <PlusIcon />} {job === null ? 'Request' : 'Try again'}
          </Button>
          {isAdmin && (
            <Button size="sm" variant="outline" disabled={add.isPending || !canAdd} onClick={() => add.mutate(false)}>
              Add only
            </Button>
          )}
        </div>
      )}
    </li>
  )
}

/** What AniDB has for the words that were searched for: anime that the other source may not know. */
export function AnidbResults({ query, isAdmin }: { query: string; isAdmin: boolean }) {
  const found = useQuery({
    queryKey: ['anidb-search', query],
    queryFn: () => api.searchAnidb(query),
    enabled: query.length > 1,
    staleTime: 60_000,
    retry: false,
  })
  // One choice of library for the whole list: a picker on each row would crowd the names.
  const library = useLibraryChoice('anime')
  const noLibrary = library.loaded && library.options.length === 0
  if (query.length < 2) return null
  const results = found.data?.results ?? []
  return (
    <section className="mt-10">
      <h2 className="text-lg font-semibold tracking-tight">On AniDB</h2>
      <p className="text-sm text-muted-foreground">
        Every anime AniDB lists under these words, also the ones the search above does not know. One is added to an anime library with its episodes.
      </p>
      {library.hasChoice && (
        <div className="mt-3 flex max-w-xs items-center gap-2 text-sm">
          <span className="shrink-0 text-muted-foreground">Add to</span>
          <LibrarySelect label="Anime library for anime from AniDB" options={library.options} value={library.libraryId} onChange={library.setLibraryId} />
        </div>
      )}
      {noLibrary && (
        <p className="mt-3 text-sm text-muted-foreground">
          There is no anime library yet.{' '}
          {isAdmin ? (
            <>
              Make one under{' '}
              <Link to="/settings" className="text-primary underline-offset-4 hover:underline">
                Settings, Libraries
              </Link>
              .
            </>
          ) : (
            'An admin makes one under Settings, Libraries.'
          )}
        </p>
      )}
      {found.isPending && <p className="mt-3 text-sm text-muted-foreground">Searching AniDB…</p>}
      {found.isError && <p className="mt-3 text-sm text-destructive">AniDB could not be searched: {found.error.message}</p>}
      {found.data && results.length === 0 && <p className="mt-3 text-sm text-muted-foreground">AniDB lists nothing under “{query}”.</p>}
      {results.length > 0 && (
        <ul className="mt-2 divide-y divide-border/60">
          {results.map((result) => (
            <Row key={result.aid} result={result} isAdmin={isAdmin} libraryId={library.libraryId} canAdd={!noLibrary} />
          ))}
        </ul>
      )}
    </section>
  )
}
