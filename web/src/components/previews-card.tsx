import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { toast } from 'sonner'

import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { Skeleton } from '@/components/ui/skeleton'
import { Switch } from '@/components/ui/switch'
import { api, type PreviewStatus } from '@/lib/api'
import { formatBytes } from '@/lib/format'

/** Why no pictures are made now. Null when there is nothing to make, or it goes on. */
function why(status: PreviewStatus): string | null {
  switch (status.waitsFor) {
    case 'night':
      return 'The rest is made at night, what is new and what is watched first.'
    case 'playback':
      return 'Somebody is watching. It goes on when nobody does.'
    case 'download':
      return 'A download for a device is prepared first.'
    case 'space':
      return 'There is too little free space. It goes on when there is more.'
    default:
      return null
  }
}

/** The small pictures shown while seeking: a switch for each library, and the space they take. */
export function PreviewsCard() {
  const queryClient = useQueryClient()
  const libraries = useQuery({ queryKey: ['libraries'], queryFn: api.libraries })
  const status = useQuery({ queryKey: ['versions', 'previews'], queryFn: api.previews, refetchInterval: 60_000 })
  const save = useMutation({
    mutationFn: ({ library, on }: { library: number; on: boolean }) => api.setLibraryPreviews(library, on),
    onSuccess: () => void queryClient.invalidateQueries({ queryKey: ['versions', 'previews'] }),
    onError: (error) => toast.error(error.message),
  })
  const data = status.data
  const waiting = data ? why(data) : null
  return (
    <Card className="bg-card/60 backdrop-blur">
      <CardHeader>
        <CardTitle>Pictures while seeking</CardTitle>
        <CardDescription>
          Small pictures of a film that an app shows above its bar while you look for a place. The server makes them at night, about 4 MB for a film, and takes
          those another program left beside the file. Switching a library off removes its pictures.
        </CardDescription>
      </CardHeader>
      <CardContent className="grid gap-4">
        {status.isPending && <Skeleton className="h-16 w-full" />}
        {status.isError && <p className="text-sm text-destructive">{status.error.message}</p>}
        {data && (
          <p className="text-sm text-muted-foreground">
            {data.done} of {data.files} {data.files === 1 ? 'file has' : 'files have'} them, {formatBytes(data.bytes)} in all.
            {data.failed > 0 && ` For ${data.failed} none could be made.`}
            {waiting && ` ${waiting}`}
          </p>
        )}
        {data?.libraries.map((library) => (
          <label key={library.libraryId} className="flex flex-wrap items-center gap-x-3 gap-y-1 text-sm">
            <Switch
              checked={library.on}
              disabled={save.isPending}
              onCheckedChange={(on) => save.mutate({ library: library.libraryId, on })}
            />
            <span className="font-medium">{libraries.data?.libraries.find((l) => l.id === library.libraryId)?.name ?? `Library ${library.libraryId}`}</span>
            <span className="text-xs text-muted-foreground">
              {library.on ? `${library.done} of ${library.files}, ${formatBytes(library.bytes)}` : 'none are made'}
            </span>
          </label>
        ))}
      </CardContent>
    </Card>
  )
}
