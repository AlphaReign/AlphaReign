import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { Loader2Icon, MoonIcon } from 'lucide-react'
import { useState } from 'react'
import { Link } from 'react-router-dom'
import { toast } from 'sonner'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { Skeleton } from '@/components/ui/skeleton'
import { api, type NightItem } from '@/lib/api'
import { nightItemLabel, nightSummary, outcome, whyLabel } from '@/lib/night-search'

const STATE_STYLE: Record<NightItem['state'], string> = {
  here: 'bg-emerald-500/15 text-emerald-600 dark:text-emerald-400',
  coming: 'bg-primary/15 text-primary',
  refused: 'bg-destructive/15 text-destructive',
  nothing: 'bg-muted text-muted-foreground',
  skipped: 'bg-muted text-muted-foreground',
  planned: 'bg-muted text-muted-foreground',
}

const when = (seconds: number) =>
  new Date(seconds * 1000).toLocaleString(undefined, { weekday: 'short', day: 'numeric', month: 'short', hour: '2-digit', minute: '2-digit' })

/** What the nightly search looked for, what it found, and what is still missing and why. */
export function NightSearchCard() {
  const queryClient = useQueryClient()
  const [run, setRun] = useState<number | undefined>()
  const report = useQuery({ queryKey: ['night-search', run ?? 'latest'], queryFn: () => api.nightSearch(run), refetchInterval: 30_000 })
  const reload = () => void queryClient.invalidateQueries({ queryKey: ['night-search'] })
  const begin = useMutation({
    mutationFn: api.beginNightSearch,
    onSuccess: ({ started }) => {
      toast.success(started ? 'The search begins' : 'A search is going on already')
      setRun(undefined)
      reload()
    },
    onError: (error) => toast.error(error.message),
  })
  const enough = useMutation({
    mutationFn: (item: NightItem) => api.setGoodEnough(item.itemId, !item.goodEnough),
    onSuccess: reload,
    onError: (error) => toast.error(error.message),
  })
  const data = report.data
  const night = data?.nights.find((n) => n.id === data.run)
  const goingOn = data?.nights.some((n) => n.finishedAt === null) ?? false
  const hour = `${String(data?.hour ?? 0).padStart(2, '0')}:00`
  return (
    <Card className="mb-6 bg-card/60 backdrop-blur">
      <CardHeader className="flex flex-wrap items-center justify-between gap-3">
        <div className="min-w-0 flex-1 basis-64">
          <CardTitle>Night search</CardTitle>
          <CardDescription>
            {data && !data.enabled
              ? 'It is switched off. '
              : `Every night at ${data ? hour : 'its hour'}: what is missing, and a better file where one lacks something, such as the dub. `}
            <Link to="/settings?tab=downloads" className="underline underline-offset-2">
              Settings
            </Link>
          </CardDescription>
        </div>
        <Button variant="outline" size="sm" disabled={begin.isPending || goingOn} onClick={() => begin.mutate()}>
          {begin.isPending || goingOn ? <Loader2Icon className="animate-spin" /> : <MoonIcon />} {goingOn ? 'Searching' : 'Search now'}
        </Button>
      </CardHeader>
      <CardContent>
        {report.isPending && <Skeleton className="h-24 w-full" />}
        {report.isError && <p className="text-sm text-destructive">Could not load the report: {report.error.message}</p>}
        {data && !night && <p className="text-sm text-muted-foreground">There was no night yet.</p>}
        {data && night && (
          <>
            <div className="mb-3 flex flex-wrap items-center gap-3 text-sm">
              <select
                aria-label="Night"
                className="h-9 rounded-md border border-input bg-background px-3 text-sm"
                value={night.id}
                onChange={(e) => setRun(Number(e.target.value))}
              >
                {data.nights.map((n) => (
                  <option key={n.id} value={n.id}>
                    {when(n.startedAt)}
                  </option>
                ))}
              </select>
              <p className="min-w-0 flex-1 basis-64 text-muted-foreground">{nightSummary(night)}</p>
            </div>
            <ul className="divide-y divide-border/60">
              {data.items.map((item) => {
                const { label, text } = outcome(item, night.finishedAt !== null)
                return (
                  <li key={item.itemId} className="flex flex-wrap items-center gap-x-3 gap-y-2 py-3 text-sm">
                    <div className="min-w-0 flex-1 basis-56">
                      <Link to={`/titles/${item.titleId}`} className="font-medium hover:underline">
                        {item.titleName}
                      </Link>{' '}
                      <span className="text-muted-foreground">{nightItemLabel(item)}</span>
                      {text && <p className="text-xs break-words text-muted-foreground">{text}</p>}
                    </div>
                    <span className="shrink-0 text-xs text-muted-foreground">{whyLabel(item.why)}</span>
                    <Badge variant="secondary" className={STATE_STYLE[item.state]}>
                      {label}
                    </Badge>
                    {item.why !== 'missing' && item.state !== 'here' && (
                      <Button
                        variant="ghost"
                        size="sm"
                        aria-pressed={item.goodEnough}
                        title="Look for nothing better for this file"
                        disabled={enough.isPending}
                        onClick={() => enough.mutate(item)}
                      >
                        {item.goodEnough ? 'Look again' : 'Good enough'}
                      </Button>
                    )}
                  </li>
                )
              })}
            </ul>
          </>
        )}
      </CardContent>
    </Card>
  )
}
