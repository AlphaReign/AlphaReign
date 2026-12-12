import { useQuery } from '@tanstack/react-query'
import { PlayIcon } from 'lucide-react'
import { Link } from 'react-router-dom'

import { Poster } from '@/components/media'
import { api, type ContinueItem } from '@/lib/api'

function label(item: ContinueItem): string {
  if (item.seasonNumber !== null && item.episodeNumber !== null) {
    return `S${String(item.seasonNumber).padStart(2, '0')}E${String(item.episodeNumber).padStart(2, '0')}${item.itemName ? ` · ${item.itemName}` : ''}`
  }
  return item.itemName ?? ''
}

/** A row of items to play: a click plays where the person stopped (or from the start). */
export function PlayRow({ heading, items }: { heading: string; items: ContinueItem[] }) {
  if (items.length === 0) return null
  return (
    <section className="mb-8">
      <h2 className="mb-3 text-lg font-semibold">{heading}</h2>
      <ul className="flex gap-4 overflow-x-auto pb-2">
        {items.map((item) => {
          const done = item.duration ? Math.min(100, (item.position / item.duration) * 100) : 0
          const name = label(item) ? `${item.titleName} · ${label(item)}` : item.titleName
          const from = item.position > 0 ? `t=${Math.floor(item.position)}&` : ''
          return (
            <li key={item.itemId} className="w-36 shrink-0">
              <Link to={`/watch/${item.itemId}?${from}name=${encodeURIComponent(name)}`} className="group block" aria-label={`Play ${name}`}>
                <div className="relative">
                  <Poster path={item.posterPath} name={item.titleName} />
                  <span className="absolute inset-0 flex items-center justify-center rounded-xl bg-black/40 opacity-0 transition group-hover:opacity-100">
                    <PlayIcon className="size-10 text-white" />
                  </span>
                  {done > 0 && (
                    <span className="absolute inset-x-2 bottom-2 h-1 overflow-hidden rounded-full bg-black/50">
                      <span className="block h-full bg-primary" style={{ width: `${done}%` }} />
                    </span>
                  )}
                </div>
                <p className="mt-2 truncate text-sm font-medium">{item.titleName}</p>
                {label(item) && <p className="truncate text-xs text-muted-foreground">{label(item)}</p>}
              </Link>
            </li>
          )
        })}
      </ul>
    </section>
  )
}

/** What the person was watching in AlphaReign, newest first. */
export function ContinueWatching() {
  const { data } = useQuery({ queryKey: ['continue-watching'], queryFn: api.continueWatching })
  return <PlayRow heading="Continue watching" items={data?.items ?? []} />
}

/** The next episode of each series the person watched lately. */
export function NextUp() {
  const { data } = useQuery({ queryKey: ['next-up'], queryFn: api.nextUp })
  return <PlayRow heading="Next up" items={data?.items ?? []} />
}
