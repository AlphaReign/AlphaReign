import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { Loader2Icon, RotateCcwIcon, Trash2Icon } from 'lucide-react'
import { useState } from 'react'
import { Link } from 'react-router-dom'
import { toast } from 'sonner'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { Skeleton } from '@/components/ui/skeleton'
import { api, type BlocklistChoice } from '@/lib/api'
import { clearChoice } from '@/lib/blocklist'
import { formatRelative } from '@/lib/format'
import { selectClass } from '@/lib/styles'

type Kind = 'all' | 'torrent' | 'usenet'

/**
 * Releases that failed: the list, why each failed, and ways to let them be taken again, one,
 * the selected ones, those of one kind or reason, or all.
 */
export function BlocklistCard() {
  const queryClient = useQueryClient()
  const blocklist = useQuery({ queryKey: ['blocklist'], queryFn: api.blocklist })
  const [kind, setKind] = useState<Kind>('all')
  const [reason, setReason] = useState('')
  const [picked, setPicked] = useState<Set<number>>(new Set())
  const done = (removed: number) => {
    toast.success(removed === 1 ? 'One release may be tried again' : `${removed} releases may be tried again`)
    setPicked(new Set())
    for (const key of [['blocklist'], ['releases'], ['title']]) void queryClient.invalidateQueries({ queryKey: key })
  }
  const unblock = useMutation({ mutationFn: api.unblock, onSuccess: () => done(1), onError: (e) => toast.error(e.message) })
  const clear = useMutation({
    mutationFn: (choice: BlocklistChoice) => api.clearBlocklist(choice),
    onSuccess: ({ removed }) => done(removed),
    onError: (e) => toast.error(e.message),
  })
  const busy = unblock.isPending || clear.isPending

  const all = blocklist.data?.blocklist ?? []
  const ofKind = all.filter((entry) => kind === 'all' || entry.protocol === kind)
  // The reasons of the entries shown, with how many have each.
  const reasons = [...ofKind.reduce((map, entry) => map.set(entry.reasonKind, (map.get(entry.reasonKind) ?? 0) + 1), new Map<string, number>())].sort(
    (a, b) => b[1] - a[1],
  )
  const shown = ofKind.filter((entry) => reason === '' || entry.reasonKind === reason)
  const pickedShown = shown.filter((entry) => picked.has(entry.id))
  const toggle = (id: number) =>
    setPicked((before) => {
      const next = new Set(before)
      if (!next.delete(id)) next.add(id)
      return next
    })
  const filtered = kind !== 'all' || reason !== ''
  const clearShown = () => {
    const choice: BlocklistChoice = clearChoice(kind, reason)
    const what = filtered ? `these ${shown.length}` : `all ${all.length}`
    if (window.confirm(`Take ${what} releases off the blocklist? They may be taken again.`)) clear.mutate(choice)
  }

  return (
    <Card className="mb-6 bg-card/60 backdrop-blur">
      <CardHeader>
        <CardTitle>Blocklist</CardTitle>
        <CardDescription>
          Releases that failed to download, or that a rule for unwanted files keeps off its movie. One that failed for good is not taken again; one that may have failed for the moment (no peer answered, nothing
          arrived) is kept off for a while and then tried again. Take any off to let it be taken.
        </CardDescription>
      </CardHeader>
      <CardContent className="grid gap-4">
        {blocklist.isPending && <Skeleton className="h-16 w-full" />}
        {blocklist.isError && <p className="text-sm text-destructive">Could not load the blocklist: {blocklist.error.message}</p>}
        {blocklist.data && all.length === 0 && <p className="text-sm text-muted-foreground">The blocklist is empty.</p>}
        {all.length > 0 && (
          <>
            <div className="flex flex-wrap items-center gap-2">
              <select
                aria-label="Which kind of release"
                className={`${selectClass} h-8 w-36`}
                value={kind}
                onChange={(e) => {
                  setKind(e.target.value as Kind)
                  setReason('')
                }}
              >
                <option value="all">Torrents and Usenet</option>
                <option value="torrent">Torrents</option>
                <option value="usenet">Usenet</option>
              </select>
              <select aria-label="Which reason" className={`${selectClass} h-8 max-w-80`} value={reason} onChange={(e) => setReason(e.target.value)}>
                <option value="">Every reason</option>
                {reasons.map(([text, count]) => (
                  <option key={text} value={text}>
                    {text} ({count})
                  </option>
                ))}
              </select>
              <Button
                size="sm"
                variant="outline"
                disabled={busy || pickedShown.length === 0}
                onClick={() => clear.mutate({ ids: pickedShown.map((entry) => entry.id) })}
              >
                <RotateCcwIcon /> Take {pickedShown.length > 0 ? pickedShown.length : ''} selected off
              </Button>
              <Button size="sm" variant="destructive" disabled={busy || shown.length === 0} onClick={clearShown}>
                {clear.isPending ? <Loader2Icon className="animate-spin" /> : <Trash2Icon />} {filtered ? `Clear these ${shown.length}` : 'Clear all'}
              </Button>
            </div>
            <ul className="divide-y divide-border/60">
              {shown.map((entry) => (
                <li key={entry.id} className="flex items-center gap-3 py-3 text-sm">
                  <input
                    type="checkbox"
                    className="size-4 accent-[var(--primary)]"
                    aria-label={`Select ${entry.releaseTitle}`}
                    checked={picked.has(entry.id)}
                    onChange={() => toggle(entry.id)}
                  />
                  <div className="min-w-0 flex-1">
                    {entry.titleId && entry.titleName ? (
                      <Link to={`/titles/${entry.titleId}`} className="font-medium hover:underline">
                        {entry.titleName}
                      </Link>
                    ) : (
                      <span className="font-medium text-muted-foreground">Title removed</span>
                    )}
                    <p className="truncate font-mono text-xs text-muted-foreground">{entry.releaseTitle}</p>
                    <p className="text-xs text-destructive">
                      {entry.reason}
                      {entry.until !== null && <span className="text-muted-foreground"> · may be tried again {formatRelative(entry.until)}</span>}
                    </p>
                  </div>
                  {entry.protocol && <Badge variant="secondary">{entry.protocol === 'torrent' ? 'Torrent' : 'Usenet'}</Badge>}
                  <span className="shrink-0 text-xs text-muted-foreground">{formatRelative(entry.at)}</span>
                  <Button
                    variant="ghost"
                    size="icon"
                    aria-label={`Allow ${entry.releaseTitle} again`}
                    title="Take it off the blocklist"
                    disabled={busy}
                    onClick={() => unblock.mutate(entry.id)}
                  >
                    <RotateCcwIcon />
                  </Button>
                </li>
              ))}
            </ul>
          </>
        )}
      </CardContent>
    </Card>
  )
}
