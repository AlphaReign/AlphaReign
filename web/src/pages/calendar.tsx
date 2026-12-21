import { useQuery } from '@tanstack/react-query'
import { CalendarIcon, CalendarPlusIcon } from 'lucide-react'
import { toast } from 'sonner'
import { useState } from 'react'
import { Link } from 'react-router-dom'
import { StateBadge } from '@/components/media'
import { EmptyState, PageHeader } from '@/components/page'
import { Button } from '@/components/ui/button'
import { Skeleton } from '@/components/ui/skeleton'
import { api, imageUrl, type CalendarEntry } from '@/lib/api'
import { serverBase } from '@/lib/server'

const DAY = new Intl.DateTimeFormat(undefined, { weekday: 'long', day: 'numeric', month: 'long' })

/** A date as people say it: Today, Tomorrow, Yesterday, else the weekday and the day. */
function dayName(date: string, today: string): string {
  const days = Math.round((Date.parse(`${date}T00:00:00Z`) - Date.parse(`${today}T00:00:00Z`)) / 86_400_000)
  if (days === 0) return 'Today'
  if (days === 1) return 'Tomorrow'
  if (days === -1) return 'Yesterday'
  return DAY.format(new Date(`${date}T12:00:00`))
}

function Entry({ entry }: { entry: CalendarEntry }) {
  const poster = imageUrl(entry.posterPath, 'w185')
  const number = entry.season !== null && entry.episode !== null ? `S${String(entry.season).padStart(2, '0')}E${String(entry.episode).padStart(2, '0')}` : null
  return (
    <li>
      <Link to={`/titles/${entry.titleId}`} className="flex items-center gap-3 rounded-lg px-2 py-2 hover:bg-muted/50">
        {poster ? (
          <img src={poster} alt="" loading="lazy" className="h-14 w-10 shrink-0 rounded object-cover" />
        ) : (
          <span className="h-14 w-10 shrink-0 rounded bg-muted" aria-hidden />
        )}
        <div className="min-w-0 flex-1">
          <p className="truncate font-medium">{entry.titleName}</p>
          <p className="truncate text-sm text-muted-foreground">{number ? `${number}${entry.episodeName ? ` · ${entry.episodeName}` : ''}` : 'Movie'}</p>
        </div>
        <StateBadge state={entry.state} className="shrink-0" />
      </Link>
    </li>
  )
}

/** The address a phone or desktop calendar can follow, shown when asked for. */
function CalendarFeed() {
  const [shown, setShown] = useState(false)
  const feed = useQuery({ queryKey: ['calendar-feed'], queryFn: api.calendarFeed, enabled: shown, staleTime: Infinity })
  const address = feed.data ? `${serverBase() || window.location.origin}${feed.data.path}.ics` : ''
  return (
    <div className="mb-6 text-sm">
      {!shown ? (
        <Button variant="ghost" size="sm" className="-ml-2" onClick={() => setShown(true)}>
          <CalendarPlusIcon /> Follow in your own calendar
        </Button>
      ) : (
        <div className="grid gap-2 rounded-xl border border-border/60 p-4">
          <p className="text-muted-foreground">
            Add this address in your calendar app as a calendar to follow. It shows the requested titles, a month back and three months ahead. Whoever has the
            address can read the calendar, so keep it to yourself.
          </p>
          <div className="flex flex-wrap items-center gap-2">
            <code className="min-w-0 flex-1 truncate rounded-lg bg-muted px-2 py-1.5 text-xs">{address || 'Loading…'}</code>
            <Button
              variant="outline"
              size="sm"
              disabled={!address}
              onClick={() =>
                navigator.clipboard.writeText(address).then(
                  () => toast.success('Copied'),
                  () => toast.error('Could not copy. Select the address and copy it.'),
                )
              }
            >
              Copy
            </Button>
          </div>
        </div>
      )}
    </div>
  )
}

/** What airs and comes out, day by day, among the titles in the catalogue. */
export function CalendarPage() {
  const [all, setAll] = useState(false)
  const calendar = useQuery({ queryKey: ['calendar'], queryFn: () => api.calendar(), staleTime: 60_000 })
  const entries = (calendar.data?.entries ?? []).filter((entry) => all || entry.requested)
  const today = calendar.data?.today ?? ''
  const days = new Map<string, CalendarEntry[]>()
  for (const entry of entries) days.set(entry.date, [...(days.get(entry.date) ?? []), entry])
  const hidden = (calendar.data?.entries.length ?? 0) - entries.length
  return (
    <>
      <PageHeader
        title="Calendar"
        description="Episodes and movies from a week ago to four weeks ahead."
        actions={
          <div role="group" aria-label="Which titles" className="inline-flex gap-1 rounded-xl bg-muted/60 p-1">
            <Button size="sm" variant={all ? 'ghost' : 'default'} aria-pressed={!all} onClick={() => setAll(false)}>
              Requested
            </Button>
            <Button size="sm" variant={all ? 'default' : 'ghost'} aria-pressed={all} onClick={() => setAll(true)}>
              Everything in the library
            </Button>
          </div>
        }
      />
      <CalendarFeed />
      {calendar.isPending && <Skeleton className="h-64 w-full" />}
      {calendar.isError && <p className="text-sm text-destructive">Could not load the calendar: {calendar.error.message}</p>}
      {calendar.data && days.size === 0 && (
        <EmptyState icon={CalendarIcon} title="Nothing in these weeks">
          {hidden > 0
            ? `${hidden} ${hidden === 1 ? 'entry is' : 'entries are'} of titles nobody has requested. Choose “Everything in the library” to see them.`
            : 'When a series you requested has a new episode coming, it shows here.'}
        </EmptyState>
      )}
      <div className="grid gap-6">
        {[...days.entries()].map(([date, list]) => (
          <section key={date} aria-label={dayName(date, today)} className={date < today ? 'opacity-60' : undefined}>
            <h3 className={`mb-1 px-2 text-sm font-medium ${date === today ? 'text-primary' : 'text-muted-foreground'}`}>{dayName(date, today)}</h3>
            <ul className="rounded-xl border border-border/60 bg-card/60 p-1">
              {list.map((entry) => (
                <Entry key={entry.itemId} entry={entry} />
              ))}
            </ul>
          </section>
        ))}
      </div>
    </>
  )
}
