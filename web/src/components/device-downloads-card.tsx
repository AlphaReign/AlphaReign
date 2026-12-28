import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { RotateCwIcon } from 'lucide-react'
import { toast } from 'sonner'

import { Button } from '@/components/ui/button'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { api, type DeviceDownload } from '@/lib/api'
import { downloadStatus } from '@/lib/device-downloads'
import { formatBytes } from '@/lib/format'

/** What this person's phones and tablets keep for watching without the server. Not shown without any. */
export function DeviceDownloadsCard() {
  const queryClient = useQueryClient()
  const downloads = useQuery({
    queryKey: ['device-downloads'],
    queryFn: api.deviceDownloads,
    refetchInterval: 30_000,
  })
  const retry = useMutation({
    mutationFn: api.retryDeviceDownload,
    onSettled: () => void queryClient.invalidateQueries({ queryKey: ['device-downloads'] }),
    onError: (error) => toast.error(error.message),
  })
  const list = downloads.data?.downloads ?? []
  if (list.length === 0) return null
  const now = downloads.dataUpdatedAt / 1000
  return (
    <Card className="bg-card/60 backdrop-blur">
      <CardHeader>
        <CardTitle>Downloads on your devices</CardTitle>
        <CardDescription>What your phones and tablets keep for watching without the server.</CardDescription>
      </CardHeader>
      <CardContent>
        <ul className="divide-y divide-border/60">
          {list.map((d) => {
            const status = downloadStatus(d, now)
            return (
              <li key={d.id} className="flex items-center gap-3 py-3 text-sm">
                <div className="min-w-0 flex-1">
                  <p className="truncate font-medium">{nameOf(d)}</p>
                  <p className="text-xs text-muted-foreground">
                    {[d.deviceName, d.versionName, status.text, d.sizeBytes ? formatBytes(d.sizeBytes) : null]
                      .filter(Boolean)
                      .join(' · ')}
                  </p>
                  {status.problem && <p className="text-xs text-destructive">{status.problem}</p>}
                </div>
                {status.canRetry && (
                  <Button variant="outline" size="sm" disabled={retry.isPending} onClick={() => retry.mutate(d.id)}>
                    <RotateCwIcon /> Try again
                  </Button>
                )}
              </li>
            )
          })}
        </ul>
      </CardContent>
    </Card>
  )
}

function nameOf(d: DeviceDownload): string {
  if (d.seasonNumber === null || d.episodeNumber === null) return d.titleName
  return `${d.titleName} · S${d.seasonNumber} E${d.episodeNumber}${d.itemName ? ` · ${d.itemName}` : ''}`
}
