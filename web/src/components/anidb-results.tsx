import { useMutation, useQuery } from '@tanstack/react-query'
import { CheckIcon, Loader2Icon, PlusIcon } from 'lucide-react'
import { useState } from 'react'
import { Link } from 'react-router-dom'
import { toast } from 'sonner'
import { Button } from '@/components/ui/button'
import { api, type AnidbResult } from '@/lib/api'

function Row({ result, isAdmin }: { result: AnidbResult; isAdmin: boolean }) {
  const [asked, setAsked] = useState(false)
  const add = useMutation({
    mutationFn: (request: boolean) => api.addAnidb(result.aid, { request }),
    onSuccess: ({ library }) => {
      setAsked(true)
      toast.success(`${result.english ?? result.name} is being added to ${library}. You are told when it is there; it can take a minute.`)
    },
    onError: (error) => toast.error(error.message),
  })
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
      </div>
      {result.titleId ? (
        <Button variant="outline" size="sm" render={<Link to={`/titles/${result.titleId}`} />}>
          In the library
        </Button>
      ) : asked ? (
        <span className="flex items-center gap-1.5 text-sm text-muted-foreground">
          <CheckIcon className="size-4" /> Being added
        </span>
      ) : (
        <div className="flex gap-2">
          <Button size="sm" disabled={add.isPending} onClick={() => add.mutate(true)}>
            {add.isPending ? <Loader2Icon className="animate-spin" /> : <PlusIcon />} Request
          </Button>
          {isAdmin && (
            <Button size="sm" variant="outline" disabled={add.isPending} onClick={() => add.mutate(false)}>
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
  if (query.length < 2) return null
  const results = found.data?.results ?? []
  return (
    <section className="mt-10">
      <h2 className="text-lg font-semibold tracking-tight">On AniDB</h2>
      <p className="text-sm text-muted-foreground">
        Every anime AniDB lists under these words, also the ones the search above does not know. One is added to your anime library with its episodes.
      </p>
      {found.isPending && <p className="mt-3 text-sm text-muted-foreground">Searching AniDB…</p>}
      {found.isError && <p className="mt-3 text-sm text-destructive">AniDB could not be searched: {found.error.message}</p>}
      {found.data && results.length === 0 && <p className="mt-3 text-sm text-muted-foreground">AniDB lists nothing under “{query}”.</p>}
      {results.length > 0 && (
        <ul className="mt-2 divide-y divide-border/60">
          {results.map((result) => (
            <Row key={result.aid} result={result} isAdmin={isAdmin} />
          ))}
        </ul>
      )}
    </section>
  )
}
