import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { CheckIcon, Loader2Icon, XIcon } from 'lucide-react'
import { Link } from 'react-router-dom'
import { toast } from 'sonner'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { api, imageUrl, type PendingRequest } from '@/lib/api'
import { formatRelative } from '@/lib/format'

/** The requests that wait for an admin, with a button to allow each and one to turn it down. Nothing shows when none waits. */
export function PendingRequests({ isAdmin }: { isAdmin: boolean }) {
  const queryClient = useQueryClient()
  const pending = useQuery({ queryKey: ['requests', 'pending'], queryFn: api.pendingRequests, refetchInterval: 60_000 })
  const refresh = () => {
    for (const queryKey of [['requests'], ['titles'], ['title'], ['home'], ['history']]) void queryClient.invalidateQueries({ queryKey })
  }
  const decide = useMutation({
    mutationFn: async ({ request, allow }: { request: PendingRequest; allow: boolean }): Promise<void> => {
      if (allow) await api.approveRequest(request.id)
      else await api.declineRequest(request.id)
    },
    onSuccess: (_, { request, allow }) => {
      toast.success(allow ? `${request.titleName} is requested now` : `Turned down ${request.titleName}`)
      refresh()
    },
    onError: (error) => toast.error(error.message),
  })
  const cancel = useMutation({
    mutationFn: (request: PendingRequest) => api.cancelRequest(request.id),
    onSuccess: refresh,
    onError: (error) => toast.error(error.message),
  })
  const list = pending.data?.requests ?? []
  if (list.length === 0) return null
  return (
    <Card className="mb-6 border-primary/30 bg-card/60 backdrop-blur">
      <CardHeader>
        <CardTitle>{isAdmin ? 'Requests that wait for you' : 'Waiting for an admin'}</CardTitle>
        <CardDescription>
          {isAdmin ? 'Nothing is searched for or downloaded until you allow a request.' : 'An admin has to allow these before AlphaReign starts on them.'}
        </CardDescription>
      </CardHeader>
      <CardContent>
        <ul className="divide-y divide-border/60">
          {list.map((request) => {
            const poster = imageUrl(request.posterPath, 'w185')
            return (
              <li key={request.id} className="flex flex-wrap items-center gap-3 py-3">
                {poster ? (
                  <img src={poster} alt="" className="h-14 w-10 shrink-0 rounded object-cover" />
                ) : (
                  <span className="h-14 w-10 shrink-0 rounded bg-muted" aria-hidden />
                )}
                <div className="min-w-0 flex-1">
                  <Link to={`/titles/${request.titleId}`} className="truncate font-medium hover:underline">
                    {request.titleName}
                    {request.year ? ` (${request.year})` : ''}
                  </Link>
                  <p className="truncate text-xs text-muted-foreground">
                    {isAdmin ? `Asked for by ${request.username} ` : 'Asked for '}
                    {formatRelative(request.createdAt)}
                    {request.episodes ? `: only ${request.episodes.join(', ')}` : ''}
                  </p>
                </div>
                {isAdmin ? (
                  <>
                    <Button size="sm" disabled={decide.isPending} onClick={() => decide.mutate({ request, allow: true })}>
                      {decide.isPending ? <Loader2Icon className="animate-spin" /> : <CheckIcon />} Allow
                    </Button>
                    <Button size="sm" variant="ghost" disabled={decide.isPending} onClick={() => decide.mutate({ request, allow: false })}>
                      <XIcon /> Turn down
                    </Button>
                  </>
                ) : (
                  <Button size="sm" variant="ghost" disabled={cancel.isPending} onClick={() => cancel.mutate(request)}>
                    <XIcon /> Take back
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
