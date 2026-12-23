import { useQuery } from '@tanstack/react-query'
import { ArrowLeftIcon, LibraryIcon, PlayIcon } from 'lucide-react'
import { useDeferredValue, useState } from 'react'
import { Link, useParams } from 'react-router-dom'

import { HomeTileCard } from '@/components/home-tile'
import { Poster } from '@/components/media'
import { EmptyState, PageHeader } from '@/components/page'
import { FilmMoreButtons, FilmPlayButton, SeriesPlayButton } from '@/components/series-play'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Skeleton } from '@/components/ui/skeleton'
import { api } from '@/lib/api'

// The pages of a child's profile: what is here to watch, and nothing to manage or to ask for. The
// server decides what they get (crates/ar-server/src/profiles.rs).

/** Everything the child may watch, with a search. */
export function ChildLibraryPage() {
  const [words, setWords] = useState('')
  const q = useDeferredValue(words.trim())
  const list = useQuery({ queryKey: ['watch-home', 'library', q], queryFn: () => api.playLibrary(q), placeholderData: (old) => old })
  const tiles = list.data?.tiles ?? []
  return (
    <>
      <PageHeader title="Library" />
      <Input
        type="search"
        aria-label="Search the library"
        placeholder="Search"
        className="mb-6 h-10 max-w-sm"
        value={words}
        onChange={(event) => setWords(event.target.value)}
      />
      {list.isPending ? (
        <Skeleton className="h-64 w-full" />
      ) : tiles.length === 0 ? (
        <EmptyState icon={LibraryIcon} title={q ? 'Nothing with that name' : 'Nothing here yet'}>
          {q ? 'Try another word.' : 'A grown-up can choose more libraries or another age for this profile.'}
        </EmptyState>
      ) : (
        <ul className="flex flex-wrap gap-x-4 gap-y-6">
          {tiles.map((tile) => (
            <HomeTileCard key={tile.titleId} tile={tile} />
          ))}
        </ul>
      )}
    </>
  )
}

/** One film, or a series with the episodes that are here. */
export function ChildTitlePage() {
  const id = Number(useParams().id)
  const title = useQuery({ queryKey: ['title', id], queryFn: () => api.title(id), enabled: Number.isInteger(id) })
  if (title.isError) {
    return (
      <EmptyState icon={LibraryIcon} title="This is not here">
        <Link to="/library" className="underline">
          Back to the library
        </Link>
      </EmptyState>
    )
  }
  if (!title.data) return <Skeleton className="h-96 w-full" />
  const t = title.data.title
  const here = t.items.filter((i) => (i.state === 'on_disk' || i.state === 'watched') && !i.unplayable)
  const film = t.kind === 'movie' ? here[0] : undefined
  const seasons = [...new Set(here.map((i) => i.seasonNumber ?? 0))].sort((a, b) => (a || 999) - (b || 999))
  return (
    <article>
      <Button variant="ghost" size="sm" className="mb-6 -ml-2" render={<Link to="/library" />}>
        <ArrowLeftIcon /> Library
      </Button>
      <div className="grid gap-8 md:grid-cols-[14rem_1fr]">
        <Poster path={t.posterPath} name={t.name} className="max-w-36 md:max-w-56" />
        <div className="min-w-0">
          <h1 className="text-3xl font-semibold tracking-tight sm:text-4xl">{t.name}</h1>
          <p className="mt-2 text-sm text-muted-foreground">{[t.year, t.runtimeMinutes ? `${t.runtimeMinutes} min` : null].filter(Boolean).join(' · ')}</p>
          <div className="mt-6 flex flex-wrap items-center gap-2">
            {film && <FilmPlayButton itemId={film.id} name={t.name} />}
            {film && <FilmMoreButtons itemId={film.id} titleId={t.id} name={t.name} />}
            {t.kind === 'series' && here.length > 0 && <SeriesPlayButton titleId={t.id} />}
            {here.length === 0 && <span className="text-sm text-muted-foreground">There is nothing to play here yet.</span>}
          </div>
          {t.overview && <p className="mt-6 max-w-3xl leading-relaxed text-muted-foreground">{t.overview}</p>}
        </div>
      </div>
      {t.kind === 'series' &&
        seasons.map((season) => (
          <section key={season} className="mt-10">
            <h2 className="mb-2 text-lg font-medium">{season === 0 ? 'Specials' : `Season ${season}`}</h2>
            <ul className="divide-y divide-border/60">
              {here
                .filter((i) => (i.seasonNumber ?? 0) === season)
                .map((episode) => (
                  <li key={episode.id}>
                    <Link
                      to={`/watch/${episode.id}`}
                      className="flex items-center gap-3 rounded-lg px-2 py-3 text-sm outline-none ring-ring hover:bg-muted/50 focus-visible:ring-2"
                    >
                      <PlayIcon className="size-4 shrink-0 text-primary" />
                      <span className="w-8 shrink-0 text-muted-foreground tabular-nums">{episode.episodeNumber}</span>
                      <span className="truncate">{episode.name ?? `Episode ${episode.episodeNumber ?? ''}`}</span>
                    </Link>
                  </li>
                ))}
            </ul>
          </section>
        ))}
    </article>
  )
}
