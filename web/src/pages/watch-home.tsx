// The home page for watching: what the person is in the middle of, what comes next, what came
// in lately, and a row for each library. Like the server's other pages, built from its parts.

import { useQuery } from '@tanstack/react-query'
import { Link } from 'react-router-dom'

import { ContinueWatching, NextUp } from '@/components/continue-watching'
import { Poster } from '@/components/media'
import { PageHeader } from '@/components/page'
import { api, type User } from '@/lib/api'

function TitleRow({ heading, titles }: { heading: string; titles: { id: number; name: string; posterPath: string | null; year: number | null }[] }) {
  if (titles.length === 0) return null
  return (
    <section className="mb-8">
      <h2 className="mb-3 text-lg font-semibold">{heading}</h2>
      <ul className="flex gap-4 overflow-x-auto pb-2">
        {titles.map((t) => (
          <li key={t.id} className="w-36 shrink-0">
            <Link to={`/titles/${t.id}`} className="block">
              <Poster path={t.posterPath} name={t.name} />
              <p className="mt-2 truncate text-sm font-medium">{t.name}</p>
              {t.year && <p className="text-xs text-muted-foreground">{t.year}</p>}
            </Link>
          </li>
        ))}
      </ul>
    </section>
  )
}

export function WatchHomePage({ user }: { user: User }) {
  const home = useQuery({ queryKey: ['home'], queryFn: api.home })
  const libraries = useQuery({ queryKey: ['libraries'], queryFn: api.libraries })
  const titles = useQuery({ queryKey: ['titles', 'all'], queryFn: () => api.titles() })
  const recent = (home.data?.recent ?? []).map((r) => ({ id: r.titleId, name: r.name, posterPath: r.posterPath, year: r.year }))
  const playable = (titles.data?.titles ?? []).filter((t) => t.state === 'on_disk' || t.state === 'watched' || t.episodesOnDisk > 0)
  return (
    <>
      <PageHeader title={`Welcome, ${user.displayName ?? user.username}`} />
      <ContinueWatching />
      <NextUp />
      <TitleRow heading="Recently added" titles={recent} />
      {(libraries.data?.libraries ?? [])
        .filter((l) => l.kind !== 'music')
        .map((library) => (
          <TitleRow key={library.id} heading={library.name} titles={playable.filter((t) => t.libraryId === library.id).slice(0, 40)} />
        ))}
    </>
  )
}
