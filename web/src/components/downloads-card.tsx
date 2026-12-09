import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { Loader2Icon, RotateCcwIcon, XIcon } from 'lucide-react'
import { Link } from 'react-router-dom'
import { toast } from 'sonner'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { Skeleton } from '@/components/ui/skeleton'
import { api, type Download } from '@/lib/api'
import { formatBytes, formatRelative } from '@/lib/format'

const LABEL: Record<Download['state'], string> = {
  queued: 'Waiting',
  downloading: 'Downloading',
  verifying: 'Checking',
  repairing: 'Repairing',
  unpacking: 'Unpacking',
  importing: 'Importing',
  imported: 'Imported',
  failed: 'Failed',
  cancelled: 'Cancelled',
  paused: 'Paused',
}

const ACTIVE: Download['state'][] = ['queued', 'downloading', 'verifying', 'repairing', 'unpacking', 'importing', 'paused']

function Row({ download }: { download: Download }) {
  const cancel = useMutation({
    mutationFn: () => api.cancelDownload(download.id),
    onSuccess: () => toast.success('Download stopped. AlphaReign will look for another release.'),
    onError: (error) => toast.error(error.message),
  })
  const active = ACTIVE.includes(download.state)
  const percent = download.totalBytes > 0 ? Math.min(100, Math.round((download.doneBytes / download.totalBytes) * 100)) : 0
  const tone =
    download.state === 'failed'
      ? 'bg-destructive/15 text-destructive'
      : download.state === 'imported'
        ? 'bg-emerald-500/15 text-emerald-600 dark:text-emerald-400'
        : active
          ? 'bg-primary/15 text-primary'
          : 'bg-muted text-muted-foreground'
  return (
    <li className="py-3 text-sm">
      <div className="flex items-center gap-3">
        <Badge variant="secondary" className={tone}>
          {LABEL[download.state]}
        </Badge>
        {download.protocol === 'torrent' && (
          <Badge variant="outline">{download.seeding ? `Seeding · ${formatBytes(download.uploadedBytes)} given back` : 'Torrent'}</Badge>
        )}
        <div className="min-w-0 flex-1">
          <Link to={`/titles/${download.titleId}`} className="font-medium hover:underline">
            {download.titleName}
          </Link>
          <p className="truncate font-mono text-xs text-muted-foreground">{download.name}</p>
        </div>
        <span className="shrink-0 text-right text-xs text-muted-foreground tabular-nums">
          {download.state === 'downloading'
            ? `${formatBytes(download.doneBytes)} of ${formatBytes(download.totalBytes)}${download.speed ? ` · ${formatBytes(download.speed)}/s` : ''}`
            : `${formatBytes(download.totalBytes)} · ${formatRelative(download.finishedAt ?? download.startedAt ?? download.createdAt)}`}
        </span>
        {active && (
          <Button
            variant="ghost"
            size="icon"
            aria-label={`Stop the download of ${download.titleName}`}
            disabled={cancel.isPending}
            onClick={() => cancel.mutate()}
          >
            {cancel.isPending ? <Loader2Icon className="animate-spin" /> : <XIcon />}
          </Button>
        )}
      </div>
      {download.state === 'downloading' && (
        <div
          role="progressbar"
          aria-label={`Download progress of ${download.titleName}`}
          aria-valuenow={percent}
          aria-valuemin={0}
          aria-valuemax={100}
          className="mt-2 h-1.5 overflow-hidden rounded-full bg-muted"
        >
          <div className="h-full rounded-full ar-gradient transition-[width] duration-700" style={{ width: `${percent}%` }} />
        </div>
      )}
      {download.error && <p className="mt-1 text-xs text-destructive">{download.error}</p>}
    </li>
  )
}

export function DownloadsCard() {
  const downloads = useQuery({ queryKey: ['downloads'], queryFn: api.downloads })
  const list = downloads.data?.downloads ?? []
  return (
    <Card className="mb-6 bg-card/60 backdrop-blur">
      <CardHeader>
        <CardTitle>Downloads</CardTitle>
        <CardDescription>What is downloading now, then the most recent finished and failed downloads.</CardDescription>
      </CardHeader>
      <CardContent>
        {downloads.isPending && <Skeleton className="h-16 w-full" />}
        {downloads.isError && <p className="text-sm text-destructive">Could not load downloads: {downloads.error.message}</p>}
        {downloads.data && list.length === 0 && <p className="text-sm text-muted-foreground">Nothing has been downloaded yet.</p>}
        {list.length > 0 && (
          <ul className="divide-y divide-border/60">
            {list.map((download) => (
              <Row key={download.id} download={download} />
            ))}
          </ul>
        )}
      </CardContent>
    </Card>
  )
}

/** Releases that failed and will not be taken again, with a way to allow one again. */
export function BlocklistCard() {
  const queryClient = useQueryClient()
  const blocklist = useQuery({ queryKey: ['blocklist'], queryFn: api.blocklist })
  const unblock = useMutation({
    mutationFn: api.unblock,
    onSuccess: () => {
      toast.success('The release may be tried again')
      void queryClient.invalidateQueries({ queryKey: ['blocklist'] })
      void queryClient.invalidateQueries({ queryKey: ['releases'] })
    },
    onError: (error) => toast.error(error.message),
  })
  const list = blocklist.data?.blocklist ?? []
  if (blocklist.isPending || (blocklist.data && list.length === 0)) return null
  return (
    <Card className="mb-6 bg-card/60 backdrop-blur">
      <CardHeader>
        <CardTitle>Blocklist</CardTitle>
        <CardDescription>Releases that failed. AlphaReign does not take them again unless you allow it.</CardDescription>
      </CardHeader>
      <CardContent>
        {blocklist.isError && <p className="text-sm text-destructive">Could not load the blocklist: {blocklist.error.message}</p>}
        <ul className="divide-y divide-border/60">
          {list.map((entry) => (
            <li key={entry.id} className="flex items-center gap-3 py-3 text-sm">
              <div className="min-w-0 flex-1">
                {entry.titleId && entry.titleName ? (
                  <Link to={`/titles/${entry.titleId}`} className="font-medium hover:underline">
                    {entry.titleName}
                  </Link>
                ) : (
                  <span className="font-medium text-muted-foreground">Title removed</span>
                )}
                <p className="truncate font-mono text-xs text-muted-foreground">{entry.releaseTitle}</p>
                <p className="text-xs text-destructive">{entry.reason}</p>
              </div>
              <span className="shrink-0 text-xs text-muted-foreground">{formatRelative(entry.at)}</span>
              <Button
                variant="ghost"
                size="icon"
                aria-label={`Allow ${entry.releaseTitle} again`}
                title="Allow again"
                disabled={unblock.isPending}
                onClick={() => unblock.mutate(entry.id)}
              >
                <RotateCcwIcon />
              </Button>
            </li>
          ))}
        </ul>
      </CardContent>
    </Card>
  )
}
