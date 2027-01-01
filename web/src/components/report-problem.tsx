import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { CaptionsIcon, CheckIcon, FlagIcon, Loader2Icon, RefreshCwIcon } from 'lucide-react'
import { useState } from 'react'
import { Link } from 'react-router-dom'
import { toast } from 'sonner'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { DropdownMenu, DropdownMenuContent, DropdownMenuGroup, DropdownMenuItem, DropdownMenuLabel, DropdownMenuTrigger } from '@/components/ui/dropdown-menu'
import { api, type Problem, type ProblemKind } from '@/lib/api'
import { formatRelative } from '@/lib/format'

const KINDS: { value: ProblemKind; label: string }[] = [
  { value: 'video', label: 'The picture is bad or wrong' },
  { value: 'audio', label: 'The sound is bad, missing or in the wrong language' },
  { value: 'subtitles', label: 'The subtitles are missing or wrong' },
  { value: 'other', label: 'Something else' },
]

const WHAT: Record<ProblemKind, string> = { video: 'Picture', audio: 'Sound', subtitles: 'Subtitles', other: 'Other' }

/** Say that a file is not right. An admin sees it and can have the file replaced. */
export function ReportProblem({ itemId, label, compact }: { itemId: number; label: string; compact?: boolean }) {
  const queryClient = useQueryClient()
  const report = useMutation({
    mutationFn: (kind: ProblemKind) => api.reportProblem(itemId, kind, ''),
    onSuccess: ({ problem }) => {
      toast.success(problem.state === 'resolved' ? 'Thank you. AlphaReign is looking for another copy.' : 'Thank you. An admin will look at it.')
      for (const queryKey of [['problems'], ['title'], ['titles'], ['home']]) void queryClient.invalidateQueries({ queryKey })
    },
    onError: (error) => toast.error(error.message),
  })
  return (
    <DropdownMenu>
      <DropdownMenuTrigger
        render={
          compact ? (
            <Button
              variant="ghost"
              size="icon-sm"
              aria-label={`Report a problem with ${label}`}
              title="Report a problem with this file"
              disabled={report.isPending}
            >
              {report.isPending ? <Loader2Icon className="animate-spin" /> : <FlagIcon />}
            </Button>
          ) : (
            <Button variant="ghost" disabled={report.isPending}>
              {report.isPending ? <Loader2Icon className="animate-spin" /> : <FlagIcon />} Report a problem
            </Button>
          )
        }
      />
      <DropdownMenuContent align="end" className="w-72">
        <DropdownMenuGroup>
          <DropdownMenuLabel>What is wrong with {label}?</DropdownMenuLabel>
          {KINDS.map((kind) => (
            <DropdownMenuItem key={kind.value} className="whitespace-normal" onClick={() => report.mutate(kind.value)}>
              {kind.label}
            </DropdownMenuItem>
          ))}
        </DropdownMenuGroup>
      </DropdownMenuContent>
    </DropdownMenu>
  )
}

/** The reports that wait for the admin. Nothing shows when there are none. */
export function ProblemsCard() {
  const queryClient = useQueryClient()
  const problems = useQuery({ queryKey: ['problems'], queryFn: api.problems, refetchInterval: 60_000 })
  const [busy, setBusy] = useState<number | null>(null)
  const resolve = useMutation({
    mutationFn: ({ problem, action }: { problem: Problem; action: 'replace' | 'subtitles' | 'close' }) => api.resolveProblem(problem.id, action),
    onMutate: ({ problem }) => setBusy(problem.id),
    onSettled: () => setBusy(null),
    onSuccess: ({ problem }) => {
      toast.success(problem.resolution ?? 'Closed')
      for (const queryKey of [['problems'], ['title'], ['titles'], ['home'], ['history'], ['downloads']]) void queryClient.invalidateQueries({ queryKey })
    },
    onError: (error) => toast.error(error.message),
  })
  const open = (problems.data?.problems ?? []).filter((problem) => problem.state === 'open')
  if (open.length === 0) return null
  return (
    <Card className="mb-6 border-amber-500/30 bg-card/60 backdrop-blur">
      <CardHeader>
        <CardTitle>Reported problems</CardTitle>
        <CardDescription>Somebody says these files are not right. Replace looks for another release. The file stays until the new one is here, and its own release is not taken again.</CardDescription>
      </CardHeader>
      <CardContent>
        <ul className="divide-y divide-border/60">
          {open.map((problem) => (
            <li key={problem.id} className="flex flex-wrap items-center justify-between gap-3 py-3">
              <div className="min-w-0">
                <p className="font-medium">
                  <Link to={`/titles/${problem.titleId}`} className="underline-offset-4 hover:underline">
                    {problem.itemName}
                  </Link>
                </p>
                <p className="text-xs text-muted-foreground">
                  {WHAT[problem.kind]} · {problem.username} · {formatRelative(problem.at)}
                  {problem.note && ` · ${problem.note}`}
                </p>
              </div>
              <div className="flex flex-wrap gap-1.5">
                <Button size="sm" disabled={busy === problem.id} onClick={() => resolve.mutate({ problem, action: 'replace' })}>
                  {busy === problem.id ? <Loader2Icon className="animate-spin" /> : <RefreshCwIcon />} Replace the file
                </Button>
                {problem.kind === 'subtitles' && (
                  <Button variant="outline" size="sm" disabled={busy === problem.id} onClick={() => resolve.mutate({ problem, action: 'subtitles' })}>
                    <CaptionsIcon /> Find subtitles
                  </Button>
                )}
                <Button variant="ghost" size="sm" disabled={busy === problem.id} onClick={() => resolve.mutate({ problem, action: 'close' })}>
                  <CheckIcon /> Close
                </Button>
              </div>
            </li>
          ))}
        </ul>
      </CardContent>
    </Card>
  )
}
