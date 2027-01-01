import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { CaptionsIcon, CaptionsOffIcon, DownloadIcon, Loader2Icon, RefreshCwIcon, SearchIcon, Trash2Icon, ZapIcon } from 'lucide-react'
import { useState } from 'react'
import { Link } from 'react-router-dom'
import { toast } from 'sonner'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { api, type ItemState, type Release } from '@/lib/api'
import { formatBytes, formatRelative } from '@/lib/format'
import { isSafeHttpUrl } from '@/lib/server'
import { foundLine } from '@/lib/releases'

function Row({ release, itemId, canGrab, replaces }: { release: Release; itemId: number; canGrab: boolean; replaces: boolean }) {
  const queryClient = useQueryClient()
  const grab = useMutation({
    mutationFn: () => api.grabRelease(release.id),
    onSuccess: () => {
      toast.success(replaces ? 'Download started. It replaces the file when it is done.' : 'Download started')
      for (const queryKey of [['releases', itemId], ['title'], ['titles'], ['downloads']]) void queryClient.invalidateQueries({ queryKey })
    },
    onError: (error) => toast.error(error.message),
  })
  return (
    <li className="flex items-start gap-3 py-2.5 text-sm">
      <div className="min-w-0 flex-1">
        <p className="break-all font-mono text-xs">{release.title}</p>
        <p className="mt-0.5 flex flex-wrap items-center gap-x-2 gap-y-1 text-xs text-muted-foreground">
          {release.quality && <Badge variant="outline">{release.quality}</Badge>}
          {release.pack && <Badge variant="outline">Season pack</Badge>}
          {release.preferred.map((entry) => (
            <Badge key={entry}>{entry}</Badge>
          ))}
          {release.formats.map((format) => (
            <Badge key={format} variant="secondary">
              {format}
            </Badge>
          ))}
          {release.formatScore !== 0 && <span className="tabular-nums">score {release.formatScore > 0 ? `+${release.formatScore}` : release.formatScore}</span>}
          <span>{release.sizeBytes > 0 ? formatBytes(release.sizeBytes) : 'size unknown'}</span>
          {release.indexerName && <span>{release.indexerName}</span>}
          <span>{release.protocol === 'usenet' ? 'Usenet' : 'torrent'}</span>
          {release.freeleech && <Badge variant="secondary">Freeleech</Badge>}
          {release.seeders !== null && (
            <span>
              {release.seeders} {release.seeders === 1 ? 'seeder' : 'seeders'}
            </span>
          )}
          {release.publishedAt && <span>posted {formatRelative(release.publishedAt)}</span>}
          {release.grabbedAt && <span className="text-primary">grabbed {formatRelative(release.grabbedAt)}</span>}
          {isSafeHttpUrl(release.infoUrl) && (
            <a href={release.infoUrl} target="_blank" rel="noreferrer" className="underline underline-offset-2 hover:text-foreground">
              its page
            </a>
          )}
        </p>
        {release.behind && <p className="mt-0.5 text-xs text-muted-foreground">{release.behind}</p>}
        {release.rejectedReason && (
          <p className="mt-0.5 text-xs text-amber-600 dark:text-amber-400">
            Not taken: {release.rejectedReason}.
            {(release.rejectedReason.includes('blocklist') || release.rejectedReason.startsWith('It failed to download')) && (
              <>
                {' '}
                <Link to="/activity?tab=blocklist" className="underline">
                  See the blocklist
                </Link>
              </>
            )}
          </p>
        )}
      </div>
      <Button
        variant={release.rejectedReason ? 'ghost' : 'outline'}
        size="sm"
        disabled={!canGrab || grab.isPending}
        title={
          canGrab
            ? replaces
              ? 'Download this release and replace the file with it'
              : undefined
            : 'Not possible while a download is running or the file is watched'
        }
        onClick={() => grab.mutate()}
      >
        {grab.isPending ? <Loader2Icon className="animate-spin" /> : replaces ? <RefreshCwIcon /> : <DownloadIcon />}
        <span className="sr-only sm:not-sr-only">{replaces ? 'Replace' : 'Download'}</span>
      </Button>
    </li>
  )
}

/** Remove the item's file by hand, with or without a new search. Asks before it deletes. */
function FileActions({ itemId, refresh }: { itemId: number; refresh: () => void }) {
  const [asking, setAsking] = useState<'delete' | 'again' | null>(null)
  const remove = useMutation({
    mutationFn: (again: boolean) => api.deleteItemFile(itemId, { searchAgain: again, block: again }),
    onSuccess: (data, again) => {
      toast.success(
        again ? `Deleted the file (${formatBytes(data.freedBytes)}). Searching for another release.` : `Deleted the file (${formatBytes(data.freedBytes)})`,
      )
      setAsking(null)
      refresh()
    },
    onError: (error) => toast.error(error.message),
  })
  const subtitles = useMutation({
    mutationFn: () => api.findSubtitles(itemId),
    onSuccess: () => toast.success('Looking for subtitles. They are put beside the file when found.'),
    onError: (error) => toast.error(error.message),
  })
  const wrong = useMutation({
    mutationFn: () => api.wrongSubtitles(itemId),
    onSuccess: ({ removed }) =>
      toast.success(
        removed > 0 ? 'The subtitles are deleted and AlphaReign looks for others.' : 'AlphaReign fetched no subtitles for this file. It looks for some now.',
      ),
    onError: (error) => toast.error(error.message),
  })
  if (asking) {
    return (
      <div
        role="alertdialog"
        aria-label="Delete the file"
        className="flex flex-wrap items-center gap-2 rounded-lg border border-destructive/40 bg-destructive/10 px-3 py-2 text-sm"
      >
        <span className="min-w-0 flex-1">
          {asking === 'again'
            ? 'Delete the file from disk, never take this release again, and search for another one now?'
            : 'Delete the file from disk? Nothing is searched for.'}
        </span>
        <Button variant="destructive" size="sm" disabled={remove.isPending} onClick={() => remove.mutate(asking === 'again')}>
          {remove.isPending ? <Loader2Icon className="animate-spin" /> : <Trash2Icon />} Delete
        </Button>
        <Button variant="ghost" size="sm" disabled={remove.isPending} onClick={() => setAsking(null)}>
          Keep
        </Button>
      </div>
    )
  }
  return (
    <div className="flex flex-wrap gap-2">
      <Button variant="outline" size="sm" disabled={subtitles.isPending} title="Look for subtitles for this file now" onClick={() => subtitles.mutate()}>
        {subtitles.isPending ? <Loader2Icon className="animate-spin" /> : <CaptionsIcon />} Find subtitles
      </Button>
      <Button
        variant="outline"
        size="sm"
        disabled={wrong.isPending}
        title="Delete the subtitles AlphaReign fetched for this file, never take those again, and look for others"
        onClick={() => wrong.mutate()}
      >
        {wrong.isPending ? <Loader2Icon className="animate-spin" /> : <CaptionsOffIcon />} Wrong subtitles
      </Button>
      <Button variant="outline" size="sm" onClick={() => setAsking('again')}>
        <RefreshCwIcon /> Delete and search again
      </Button>
      <Button variant="ghost" size="sm" className="text-destructive hover:text-destructive" onClick={() => setAsking('delete')}>
        <Trash2Icon /> Delete file
      </Button>
    </div>
  )
}

/**
 * Everything an admin can do by hand for one movie or episode: delete its file, search again, and choose a
 * release from all that the indexers have, best first, with the reason when one was not taken.
 */
export function ReleasesPanel({ itemId, state, kind }: { itemId: number; state: ItemState; kind: 'movie' | 'episode' }) {
  const queryClient = useQueryClient()
  const refresh = () => {
    for (const queryKey of [['releases', itemId], ['title'], ['titles'], ['downloads'], ['home'], ['history']]) void queryClient.invalidateQueries({ queryKey })
  }
  const releases = useQuery({ queryKey: ['releases', itemId], queryFn: () => api.releases(itemId) })
  const look = useMutation({
    mutationFn: () => api.lookForReleases(itemId),
    onSuccess: (data) => {
      queryClient.setQueryData(['releases', itemId], { releases: data.releases })
      toast.success(data.found === 0 ? 'The indexers have nothing for this yet.' : `The indexers have ${data.found} releases.`)
    },
    onError: (error) => toast.error(error.message),
  })
  const auto = useMutation({
    mutationFn: () => api.searchItem(itemId),
    onSuccess: () => {
      toast.success('Searching. The best release is taken when one is found.')
      refresh()
    },
    onError: (error) => toast.error(error.message),
  })
  const hasFile = state === 'on_disk' || state === 'watched'
  // A release can be taken unless one is on its way. With a file on disk it replaces the file.
  const canGrab = state !== 'downloading' && state !== 'watched'
  const all = releases.data?.releases ?? []
  // Releases a wider search brought for other episodes are kept apart: they are no answer for
  // this one, and counting them with it made "244 found" of the 3 that were.
  const [showOthers, setShowOthers] = useState(false)
  const ofThis = all.filter((r) => !r.otherEpisode)
  const others = all.length - ofThis.length
  const list = showOthers ? all : ofThis
  const usable = ofThis.filter((r) => !r.rejectedReason).length
  return (
    <div className="grid gap-3">
      {hasFile && <FileActions itemId={itemId} refresh={refresh} />}
      <div className="flex flex-wrap items-center justify-between gap-2">
        <p className="text-sm text-muted-foreground">
          {releases.isPending
            ? 'Loading…'
            : all.length === 0
              ? 'No releases have been looked up yet.'
              : foundLine(kind, ofThis.length, usable)}
          {others > 0 && (
            <>
              {' '}
              <button type="button" className="underline" onClick={() => setShowOthers(!showOthers)}>
                {showOthers ? 'Hide' : 'Show'} {others} found for other episodes
              </button>
            </>
          )}
          {state === 'on_disk' && list.length > 0 && ' A release you choose replaces the file.'}
        </p>
        <div className="flex flex-wrap gap-2">
          {!hasFile && state !== 'downloading' && (
            <Button variant="outline" size="sm" disabled={auto.isPending} title="Search now and take the best release" onClick={() => auto.mutate()}>
              {auto.isPending ? <Loader2Icon className="animate-spin" /> : <ZapIcon />} Search and take the best
            </Button>
          )}
          <Button
            variant="outline"
            size="sm"
            disabled={look.isPending}
            title="Ask the indexers and show what they have, to choose from"
            onClick={() => look.mutate()}
          >
            {look.isPending ? <Loader2Icon className="animate-spin" /> : <SearchIcon />} Search and let me choose
          </Button>
        </div>
      </div>
      {releases.isError && <p className="text-sm text-destructive">Could not load releases: {releases.error.message}</p>}
      {list.length > 0 && (
        <ul className="divide-y divide-border/60">
          {list.map((release) => (
            <Row key={release.id} release={release} itemId={itemId} canGrab={canGrab} replaces={state === 'on_disk'} />
          ))}
        </ul>
      )}
    </div>
  )
}
