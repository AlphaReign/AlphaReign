import { CheckIcon, FilmIcon } from 'lucide-react'
import type { ReactNode } from 'react'
import { Link } from 'react-router-dom'
import { Badge } from '@/components/ui/badge'
import { imageUrl, type ItemState, type SearchResult } from '@/lib/api'
import { cn } from '@/lib/utils'

const STATE: Record<ItemState, { label: string; className: string }> = {
  not_on_disk: { label: 'Not on disk', className: 'bg-muted text-muted-foreground' },
  wanted: { label: 'Searching', className: 'bg-amber-500/15 text-amber-600 dark:text-amber-400' },
  downloading: { label: 'Downloading', className: 'bg-primary/15 text-primary' },
  on_disk: { label: 'Ready', className: 'bg-emerald-500/15 text-emerald-600 dark:text-emerald-400' },
  watched: { label: 'Watched', className: 'bg-sky-500/15 text-sky-600 dark:text-sky-400' },
  deleted: { label: 'Watched, file removed', className: 'bg-muted text-muted-foreground' },
  unavailable: { label: 'Unavailable', className: 'bg-destructive/15 text-destructive' },
}

/** The file state of a title, in words. Colour is an extra, never the only signal. */
export function StateBadge({ state, className }: { state: ItemState | null; className?: string }) {
  if (!state) return null
  const { label, className: tone } = STATE[state]
  return (
    <Badge variant="secondary" className={cn(tone, className)}>
      {label}
    </Badge>
  )
}

export function Poster({ path, name, className }: { path: string | null; name: string; className?: string }) {
  const src = imageUrl(path, 'w342')
  return (
    <div className={cn('relative aspect-[2/3] overflow-hidden rounded-xl bg-muted ring-1 ring-border/60', className)}>
      {src ? (
        <img src={src} alt="" loading="lazy" className="size-full object-cover" />
      ) : (
        <div className="flex size-full flex-col items-center justify-center gap-2 p-3 text-center text-muted-foreground">
          <FilmIcon className="size-8" aria-hidden />
          <span className="text-xs">{name}</span>
        </div>
      )}
    </div>
  )
}

const STATUS = {
  in_library: { label: 'In library', className: 'bg-emerald-500/15 text-emerald-600 dark:text-emerald-400' },
  downloading: { label: 'Downloading', className: 'bg-primary/15 text-primary' },
  requested: { label: 'Requested', className: 'bg-amber-500/15 text-amber-600 dark:text-amber-400' },
  waiting: { label: 'Waiting for an admin', className: 'bg-muted text-muted-foreground' },
}

interface CardProps {
  name: string
  year: number | null
  posterPath: string | null
  state: ItemState | null
  /** In Discover: how it stands with it here, in place of the state of its file. */
  status?: SearchResult['status']
  // A second line under the name, in place of the year alone.
  detail?: string
  to?: string
  action?: ReactNode
  /** Given while titles are being selected: the card is then a tick box and not a link. */
  onSelect?: () => void
  selected?: boolean
}

/** A poster with its name, year and state. Links to the title page when `to` is given. */
export function MediaCard({ name, year, posterPath, state, status, detail, to, action, onSelect, selected }: CardProps) {
  const body = (
    <>
      <div className="relative">
        <Poster
          path={posterPath}
          name={name}
          className={cn(
            'transition duration-300 group-hover:ring-primary/60 group-hover:shadow-xl group-hover:shadow-primary/10',
            selected && 'ring-2 ring-primary',
          )}
        />
        {onSelect && (
          <span
            aria-hidden
            className={cn(
              'absolute right-2 top-2 grid size-6 place-items-center rounded-md border backdrop-blur-md',
              selected ? 'border-primary bg-primary text-primary-foreground' : 'border-white/60 bg-black/40 text-transparent',
            )}
          >
            <CheckIcon className="size-4" />
          </span>
        )}
        {status && status !== 'none' && (
          <Badge variant="secondary" className={cn(STATUS[status].className, 'absolute left-2 top-2 bg-background/85 backdrop-blur-md')}>
            {STATUS[status].label}
          </Badge>
        )}
        {!status && state && state !== 'not_on_disk' && <StateBadge state={state} className="absolute left-2 top-2 backdrop-blur-md" />}
      </div>
      <div className="mt-2 min-w-0">
        <p className="truncate text-sm font-medium">{name}</p>
        <p className="truncate text-xs text-muted-foreground">{[year ?? 'Year unknown', detail].filter(Boolean).join(' · ')}</p>
      </div>
    </>
  )
  return (
    <div className="group ar-card-visibility flex flex-col">
      {onSelect ? (
        <button
          type="button"
          role="checkbox"
          aria-checked={selected ?? false}
          aria-label={`Select ${name}`}
          className={cn('rounded-xl text-left outline-none focus-visible:ring-2 focus-visible:ring-ring', !selected && 'opacity-80 hover:opacity-100')}
          onClick={onSelect}
        >
          {body}
        </button>
      ) : to ? (
        <Link to={to} className="rounded-xl outline-none focus-visible:ring-2 focus-visible:ring-ring">
          {body}
        </Link>
      ) : (
        body
      )}
      {action && <div className="mt-2">{action}</div>}
    </div>
  )
}

export function MediaGrid({ children }: { children: ReactNode }) {
  return <div className="grid grid-cols-2 gap-x-4 gap-y-6 sm:grid-cols-3 md:grid-cols-4 lg:grid-cols-5 xl:grid-cols-6">{children}</div>
}
