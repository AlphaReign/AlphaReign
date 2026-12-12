import { useQuery } from '@tanstack/react-query'
import { ExternalLinkIcon, LibraryIcon, PlayIcon, UserIcon } from 'lucide-react'
import { Link } from 'react-router-dom'
import { MediaCard } from '@/components/media'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { api, imageUrl, type DiscoverDetail, type MediaKind, type PersonCredit, type SearchResult } from '@/lib/api'

/** Where the page of a search result is: in the catalogue when it is there, else the page from TMDB. */
export function resultLink(result: SearchResult): string | undefined {
  if (result.titleId) return `/titles/${result.titleId}`
  return result.tmdbId ? `/discover/${result.kind}/${result.tmdbId}` : undefined
}

function People({ heading, people }: { heading: string; people: PersonCredit[] }) {
  if (people.length === 0) return null
  return (
    <section className="mt-10">
      <h2 className="mb-3 text-lg font-semibold tracking-tight">{heading}</h2>
      <ul className="-mx-1 flex gap-3 overflow-x-auto px-1 pb-2">
        {people.map((person, index) => {
          const photo = imageUrl(person.profilePath, 'w185')
          return (
            <li key={`${person.id}-${index}`} className="w-24 shrink-0">
              <Link to={`/people/${person.id}`} className="group block rounded-xl outline-none focus-visible:ring-2 focus-visible:ring-ring">
                <div className="flex aspect-[2/3] items-center justify-center overflow-hidden rounded-xl bg-muted ring-1 ring-border/60 transition group-hover:ring-primary/60">
                  {photo ? (
                    <img src={photo} alt="" loading="lazy" className="size-full object-cover" />
                  ) : (
                    <UserIcon className="size-8 text-muted-foreground" aria-hidden />
                  )}
                </div>
                <p className="mt-1.5 truncate text-xs font-medium">{person.name}</p>
                {person.role && <p className="truncate text-xs text-muted-foreground">{person.role}</p>}
              </Link>
            </li>
          )
        })}
      </ul>
    </section>
  )
}

/** The trailer, the genres and where the title can be streamed. */
export function TitleFacts({ detail }: { detail: DiscoverDetail }) {
  const stream = detail.providers.filter((p) => p.way === 'Stream' || p.way.startsWith('Free'))
  if (!detail.trailer && detail.genres.length === 0 && stream.length === 0 && !detail.imdbId && !detail.collection) return null
  return (
    <div className="mt-5 grid gap-3">
      {detail.genres.length > 0 && (
        <div className="flex flex-wrap gap-1.5">
          {detail.genres.map((genre) => (
            <Badge key={genre} variant="secondary">
              {genre}
            </Badge>
          ))}
        </div>
      )}
      <div className="flex flex-wrap items-center gap-2">
        {detail.trailer && (
          <Button
            variant="outline"
            size="sm"
            render={<a href={`https://www.youtube.com/watch?v=${encodeURIComponent(detail.trailer)}`} target="_blank" rel="noreferrer" />}
          >
            <PlayIcon /> Trailer
          </Button>
        )}
        {detail.collection && (
          <Button variant="outline" size="sm" render={<Link to={`/collections/${detail.collection.id}`} />}>
            <LibraryIcon /> Part of {detail.collection.name}
          </Button>
        )}
        {detail.imdbId && (
          <Button
            variant="ghost"
            size="sm"
            render={<a href={`https://www.imdb.com/title/${encodeURIComponent(detail.imdbId)}/`} target="_blank" rel="noreferrer" />}
          >
            <ExternalLinkIcon /> IMDb
          </Button>
        )}
      </div>
      {stream.length > 0 && (
        <div className="flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
          <span>Streams in {detail.region} on</span>
          {stream.map((provider) => {
            const logo = imageUrl(provider.logoPath, 'w185')
            return (
              <span
                key={provider.name}
                className="inline-flex items-center gap-1.5 rounded-lg border border-border/60 bg-card/60 py-1 pl-1 pr-2 text-foreground"
              >
                {logo && <img src={logo} alt="" className="size-5 rounded" />}
                {provider.name}
              </span>
            )
          })}
        </div>
      )}
    </div>
  )
}

/** Who is in it and what is like it. */
export function TitleMore({ detail }: { detail: DiscoverDetail }) {
  return (
    <>
      <People heading="Cast" people={detail.cast} />
      <People heading="Made by" people={detail.crew} />
      {detail.similar.length > 0 && (
        <section className="mt-10">
          <h2 className="mb-3 text-lg font-semibold tracking-tight">More like this</h2>
          <div className="-mx-1 flex gap-4 overflow-x-auto px-1 pb-2">
            {detail.similar.map((result) => (
              <div key={`${result.kind}-${result.tmdbId}`} className="w-32 shrink-0 sm:w-36">
                <MediaCard name={result.name} year={result.year} posterPath={result.posterPath} state={result.state} to={resultLink(result)} />
              </div>
            ))}
          </div>
        </section>
      )}
    </>
  )
}

/** The details of a title, fetched by its TMDB number and kept for an hour. */
export function useTitleDetail(kind: MediaKind, tmdbId: number | null) {
  return useQuery({
    queryKey: ['discover-title', kind, tmdbId],
    queryFn: () => api.discoverTitle(kind, tmdbId ?? 0),
    enabled: tmdbId !== null && tmdbId > 0,
    staleTime: 60 * 60 * 1000,
    retry: false,
  })
}

export function FetchedTitleFacts({ kind, tmdbId }: { kind: MediaKind; tmdbId: number }) {
  const { data } = useTitleDetail(kind, tmdbId)
  return data ? <TitleFacts detail={data} /> : null
}

export function FetchedTitleMore({ kind, tmdbId }: { kind: MediaKind; tmdbId: number }) {
  const { data } = useTitleDetail(kind, tmdbId)
  return data ? <TitleMore detail={data} /> : null
}

/**
 * Buttons that open a title in each media server that has it. Nothing shows while it is not on a
 * server. A server sees a new file only after it has looked at its folder, so this asks again every five minutes.
 */
export function PlayLinks({ titleId, quiet }: { titleId: number; quiet?: boolean }) {
  const { data } = useQuery({ queryKey: ['play-links', titleId], queryFn: () => api.playLinks(titleId), refetchInterval: 5 * 60_000, retry: false })
  if (!data || data.links.length === 0) return null
  return (
    <>
      {data.links.map((link) => (
        <Button key={link.url} variant={quiet ? 'outline' : 'default'} render={<a href={link.url} target="_blank" rel="noreferrer" />}>
          <PlayIcon /> Play on {link.kind === 'plex' ? 'Plex' : 'Jellyfin'}
          {data.links.filter((other) => other.kind === link.kind).length > 1 ? ` (${link.server})` : ''}
        </Button>
      ))}
    </>
  )
}
