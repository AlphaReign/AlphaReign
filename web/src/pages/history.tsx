import { useInfiniteQuery, useQuery } from '@tanstack/react-query'
import { DownloadIcon, HistoryIcon, Loader2Icon, XIcon } from 'lucide-react'
import { useEffect, useState } from 'react'
import { Link, useSearchParams } from 'react-router-dom'

import { EmptyState, PageHeader } from '@/components/page'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Card, CardContent } from '@/components/ui/card'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Skeleton } from '@/components/ui/skeleton'
import { api, type WatchedPlay } from '@/lib/api'
import { formatDuration } from '@/lib/format'
import { historyQuery, playedWords, whenWords } from '@/lib/watch-history'
import { selectClass } from '@/lib/styles'

function Choice({ label, value, onChange, options }: { label: string; value: string; onChange: (value: string) => void; options: [string, string][] }) {
  return (
    <div className="grid gap-1.5">
      <Label htmlFor={`history-${label}`}>{label}</Label>
      <select id={`history-${label}`} className={`${selectClass} w-full`} value={value} onChange={(event) => onChange(event.target.value)}>
        <option value="">All</option>
        {options.map(([key, name]) => (
          <option key={key} value={key}>
            {name}
          </option>
        ))}
      </select>
    </div>
  )
}

function Row({ play, showPerson }: { play: WatchedPlay; showPerson: boolean }) {
  const name = `${play.titleName}${play.itemName ? ` · ${play.itemName}` : ''}`
  const share = play.duration ? Math.min(100, Math.round((play.position / play.duration) * 100)) : null
  return (
    <li className="flex flex-wrap items-start justify-between gap-x-6 gap-y-1 py-3 text-sm">
      <div className="min-w-0 flex-1 basis-72">
        <p className="font-medium">
          {showPerson && <span className="text-primary">{play.userName}</span>}
          {showPerson && ' watched '}
          {play.titleId ? (
            <Link to={`/titles/${play.titleId}`} className="hover:underline">
              {name}
            </Link>
          ) : (
            name
          )}
        </p>
        <p className="text-xs text-muted-foreground">
          {play.device}
          {play.remote ? ', away from home' : ''} · {playedWords(play)}
        </p>
      </div>
      <div className="flex w-full items-center justify-between gap-3 sm:w-auto sm:shrink-0">
        <div className="sm:text-right">
          <p>{whenWords(play.startedAt, play.endedAt)}</p>
          <p className="text-xs text-muted-foreground">{formatDuration(play.seconds)} watched</p>
        </div>
        <Badge variant="secondary" className={play.finished ? 'bg-emerald-500/15 text-emerald-600 dark:text-emerald-400' : ''}>
          {play.finished ? 'Finished' : share === null ? 'Not finished' : `Stopped at ${share}%`}
        </Badge>
      </div>
    </li>
  )
}

/** Who watched what and when. An admin sees everyone, a person themself. */
export function HistoryPage({ isAdmin }: { isAdmin: boolean }) {
  // The filters are kept in the address, so a view can be kept as a bookmark.
  const [params, setParams] = useSearchParams()
  const get = (key: string) => params.get(key) ?? ''
  const set = (key: string, value: string) =>
    setParams(
      (old) => {
        const next = new URLSearchParams(old)
        if (value) next.set(key, value)
        else next.delete(key)
        return next
      },
      { replace: true },
    )
  const [text, setText] = useState(get('q'))
  useEffect(() => {
    const later = setTimeout(() => {
      if (text !== (params.get('q') ?? '')) set('q', text)
    }, 300)
    return () => clearTimeout(later)
    // Only typing starts the wait.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [text])
  const query = historyQuery(params)
  const filters = useQuery({ queryKey: ['watch-history', 'filters'], queryFn: api.watchHistoryFilters })
  const history = useInfiniteQuery({
    queryKey: ['watch-history', query],
    queryFn: ({ pageParam }) => api.watchHistory(query, pageParam),
    initialPageParam: null as number | null,
    getNextPageParam: (last) => last.nextCursor,
  })
  const plays = history.data?.pages.flatMap((page) => page.plays) ?? []
  const first = history.data?.pages[0]
  const filtered = query !== ''
  const named = (list: { id: number; name: string }[] | undefined) => (list ?? []).map((x): [string, string] => [String(x.id), x.name])
  return (
    <>
      <PageHeader
        title="Watch history"
        description={isAdmin ? 'Who watched what in AlphaReign, when, and on which device.' : 'What you watched in AlphaReign, when, and on which device.'}
        actions={
          <Button variant="outline" size="sm" nativeButton={false} render={<a href={api.watchHistoryFile(query)} download />}>
            <DownloadIcon /> Export as CSV
          </Button>
        }
      />
      <Card className="mb-6 bg-card/60 backdrop-blur">
        <CardContent className="grid gap-4 sm:grid-cols-2 lg:grid-cols-4">
          <div className="grid gap-1.5">
            <Label htmlFor="history-q">Title or episode</Label>
            <Input id="history-q" type="search" className="h-9" placeholder="Search" value={text} onChange={(event) => setText(event.target.value)} />
          </div>
          {isAdmin && <Choice label="Person" value={get('user')} onChange={(v) => set('user', v)} options={named(filters.data?.users)} />}
          <Choice label="Library" value={get('library')} onChange={(v) => set('library', v)} options={named(filters.data?.libraries)} />
          <Choice label="Device" value={get('device')} onChange={(v) => set('device', v)} options={(filters.data?.devices ?? []).map((d) => [d, d])} />
          <Choice
            label="Played"
            value={get('method')}
            onChange={(v) => set('method', v)}
            options={[
              ['original', 'In its own quality'],
              ['transcode', 'Converted'],
            ]}
          />
          <Choice
            label="Finished"
            value={get('finished')}
            onChange={(v) => set('finished', v)}
            options={[
              ['true', 'Finished'],
              ['false', 'Not finished'],
            ]}
          />
          <div className="grid gap-1.5">
            <Label htmlFor="history-from">From</Label>
            <Input id="history-from" type="date" className="h-9" value={get('from')} max={get('to') || undefined} onChange={(event) => set('from', event.target.value)} />
          </div>
          <div className="grid gap-1.5">
            <Label htmlFor="history-to">Up to and including</Label>
            <Input id="history-to" type="date" className="h-9" value={get('to')} min={get('from') || undefined} onChange={(event) => set('to', event.target.value)} />
          </div>
        </CardContent>
      </Card>
      {history.isError ? (
        <EmptyState icon={HistoryIcon} title="The history cannot be shown">
          {history.error.message}
        </EmptyState>
      ) : history.isPending ? (
        <Skeleton className="h-64 rounded-2xl" />
      ) : (
        <>
          <div className="mb-2 flex min-h-8 items-center gap-3 text-sm text-muted-foreground" aria-live="polite">
            {first && first.total > 0 && (
              <span>
                {first.total === 1 ? '1 play' : `${first.total} plays`}, {formatDuration(first.seconds)} watched
              </span>
            )}
            {filtered && (
              <Button
                variant="ghost"
                size="sm"
                onClick={() => {
                  setText('')
                  setParams({}, { replace: true })
                }}
              >
                <XIcon /> Clear filters
              </Button>
            )}
          </div>
          {plays.length === 0 ? (
            <EmptyState icon={HistoryIcon} title={filtered ? 'Nothing fits these filters' : 'Nothing watched yet'}>
              {filtered ? 'Change or clear the filters.' : 'What is played in AlphaReign from now on shows here. Plex and Jellyfin keep their own history.'}
            </EmptyState>
          ) : (
            <Card className="bg-card/60 backdrop-blur">
              <CardContent>
                <ul className="divide-y divide-border/60">
                  {plays.map((play) => (
                    <Row key={play.id} play={play} showPerson={isAdmin} />
                  ))}
                </ul>
                {history.hasNextPage && (
                  <Button variant="outline" className="mt-4 w-full" disabled={history.isFetchingNextPage} onClick={() => void history.fetchNextPage()}>
                    {history.isFetchingNextPage && <Loader2Icon className="animate-spin" />} Show older plays
                  </Button>
                )}
              </CardContent>
            </Card>
          )}
        </>
      )}
    </>
  )
}
