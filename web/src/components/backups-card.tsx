import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { DatabaseBackupIcon, DownloadIcon, Loader2Icon } from 'lucide-react'
import { toast } from 'sonner'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { api } from '@/lib/api'
import { formatBytes, formatRelative } from '@/lib/format'
import { serverUrl } from '@/lib/server'

/** The copies of the database: make one now, or take one to keep somewhere else. */
export function BackupsCard() {
  const queryClient = useQueryClient()
  const backups = useQuery({ queryKey: ['backups'], queryFn: api.backups })
  const make = useMutation({
    mutationFn: api.makeBackup,
    onSuccess: () => {
      void queryClient.invalidateQueries({ queryKey: ['backups'] })
      toast.success('A backup was written')
    },
    onError: (error) => toast.error(error.message),
  })
  const list = backups.data?.backups ?? []
  return (
    <Card className="bg-card/60 backdrop-blur">
      <CardHeader>
        <CardTitle>Backups</CardTitle>
        <CardDescription>
          A copy of the database holds the catalogue, the requests, the history and every setting. AlphaReign writes one each week. The media files are not in
          it.
        </CardDescription>
      </CardHeader>
      <CardContent className="grid gap-4">
        <div>
          <Button variant="outline" size="sm" disabled={make.isPending} onClick={() => make.mutate()}>
            {make.isPending ? <Loader2Icon className="animate-spin" /> : <DatabaseBackupIcon />} Back up now
          </Button>
        </div>
        {list.length === 0 ? (
          <p className="text-sm text-muted-foreground">No backup yet.</p>
        ) : (
          <ul className="divide-y divide-border/60">
            {list.map((backup) => (
              <li key={backup.name} className="flex flex-wrap items-center justify-between gap-3 py-2 text-sm">
                <div className="min-w-0">
                  <p className="truncate font-mono text-xs">{backup.name}</p>
                  <p className="text-xs text-muted-foreground">
                    {formatBytes(backup.sizeBytes)} · written {formatRelative(backup.at)}
                  </p>
                </div>
                <Button
                  variant="ghost"
                  size="sm"
                  render={<a href={serverUrl(`/api/v1/system/backups/${encodeURIComponent(backup.name)}`)} download={backup.name} />}
                >
                  <DownloadIcon /> Download
                </Button>
              </li>
            ))}
          </ul>
        )}
        <p className="text-xs text-muted-foreground">
          The copies are in <span className="font-mono">{backups.data?.folder}</span>. To put one back, stop AlphaReign and start it once with{' '}
          <span className="font-mono">--restore</span> and the file. The database of that moment is kept beside it.
        </p>
      </CardContent>
    </Card>
  )
}
