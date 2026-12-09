import { useQuery } from '@tanstack/react-query'
import { ArrowLeftIcon, SearchXIcon, UserIcon } from 'lucide-react'
import { useState } from 'react'
import { useNavigate, useParams } from 'react-router-dom'
import { MediaCard, MediaGrid } from '@/components/media'
import { EmptyState } from '@/components/page'
import { resultLink } from '@/components/title-extras'
import { Button } from '@/components/ui/button'
import { Skeleton } from '@/components/ui/skeleton'
import { api, imageUrl } from '@/lib/api'

/** A person and the movies and series they are known for. */
export function PersonPage() {
  const id = Number(useParams().id)
  const navigate = useNavigate()
  const [whole, setWhole] = useState(false)
  const query = useQuery({ queryKey: ['person', id], queryFn: () => api.person(id), enabled: Number.isInteger(id), staleTime: 60 * 60 * 1000, retry: false })

  if (query.isPending) return <Skeleton className="h-64 w-full rounded-xl" />
  if (query.isError) {
    return (
      <EmptyState icon={SearchXIcon} title="This page could not be loaded">
        {query.error.message}
      </EmptyState>
    )
  }
  const person = query.data
  const photo = imageUrl(person.profilePath, 'w342')
  const life = [person.birthday && `Born ${person.birthday}`, person.deathday && `died ${person.deathday}`, person.placeOfBirth].filter(Boolean).join(' · ')
  const biography = person.biography?.trim() ?? ''
  const long = biography.length > 600

  return (
    <article>
      <Button variant="ghost" size="sm" className="-ml-2 mb-6" onClick={() => navigate(-1)}>
        <ArrowLeftIcon /> Back
      </Button>
      <div className="grid gap-8 md:grid-cols-[12rem_1fr]">
        <div className="flex aspect-[2/3] w-full max-w-32 items-center justify-center overflow-hidden rounded-xl bg-muted ring-1 ring-border/60 md:max-w-48">
          {photo ? <img src={photo} alt="" className="size-full object-cover" /> : <UserIcon className="size-12 text-muted-foreground" aria-hidden />}
        </div>
        <div className="min-w-0">
          <h1 className="text-3xl font-semibold tracking-tight sm:text-4xl">{person.name}</h1>
          <p className="mt-2 text-sm text-muted-foreground">{[person.knownFor, life].filter(Boolean).join(' · ')}</p>
          {biography && (
            <>
              <p className="mt-5 max-w-3xl whitespace-pre-line text-pretty leading-relaxed text-muted-foreground">
                {long && !whole ? `${biography.slice(0, 600).trimEnd()}…` : biography}
              </p>
              {long && (
                <Button variant="link" size="sm" className="mt-1 px-0" onClick={() => setWhole(!whole)}>
                  {whole ? 'Show less' : 'Show more'}
                </Button>
              )}
            </>
          )}
        </div>
      </div>
      <h2 className="mb-4 mt-10 text-lg font-semibold tracking-tight">Known for</h2>
      {person.credits.length === 0 ? (
        <p className="text-sm text-muted-foreground">TMDB lists no movies or series for this person.</p>
      ) : (
        <MediaGrid>
          {person.credits.map((credit) => (
            <MediaCard
              key={`${credit.kind}-${credit.tmdbId}`}
              name={credit.name}
              year={credit.year}
              posterPath={credit.posterPath}
              state={credit.state}
              detail={credit.role ?? undefined}
              to={resultLink(credit)}
            />
          ))}
        </MediaGrid>
      )}
    </article>
  )
}
