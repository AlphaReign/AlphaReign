import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { ArrowRightIcon, CheckIcon, Loader2Icon, PenLineIcon, TriangleAlertIcon } from 'lucide-react'
import { useState } from 'react'
import { toast } from 'sonner'
import { Button } from '@/components/ui/button'
import { renameApi, type RenamePlan, type RenameReport, type RenameStep } from '@/lib/api'

/** The last part of a path, which is what changes. */
function tail(path: string) {
  return path.split('/').pop() ?? path
}

function Step({ step }: { step: RenameStep }) {
  return (
    <li className="grid gap-0.5 py-1.5">
      <span className="flex flex-wrap items-center gap-1.5 break-all">
        <span className="text-muted-foreground">{step.kind === 'folder' ? 'Folder' : 'File'}</span>
        <span className="line-through decoration-muted-foreground/60">{tail(step.from)}</span>
        <ArrowRightIcon className="size-3.5 shrink-0" aria-label="becomes" />
        <span>{tail(step.to)}</span>
      </span>
      {step.problem && (
        <span className="flex items-center gap-1 text-xs text-destructive">
          <TriangleAlertIcon className="size-3.5" aria-hidden /> Skipped: {step.problem}
        </span>
      )}
    </li>
  )
}

/**
 * "Rename to the current naming" for one title or a whole library: first a list of what would
 * move (old name, new name, and what would be skipped), then, on a second press, the renaming.
 */
export function RenamePanel({ scope, id }: { scope: 'title' | 'library'; id: number }) {
  const queryClient = useQueryClient()
  const [looking, setLooking] = useState(false)
  const [report, setReport] = useState<RenameReport | null>(null)
  const plans = useQuery({
    queryKey: ['rename-plan', scope, id],
    queryFn: async (): Promise<RenamePlan[]> =>
      scope === 'title' ? [(await renameApi.titlePlan(id)).plan].filter((p) => p.steps.length > 0) : (await renameApi.libraryPlans(id)).plans,
    enabled: looking,
  })
  const rename = useMutation({
    mutationFn: async () => (scope === 'title' ? renameApi.renameTitle(id) : renameApi.renameLibrary(id)),
    onSuccess: ({ report }) => {
      setReport(report)
      setLooking(false)
      if (report.skipped.length === 0) toast.success(`Renamed ${report.done.length} ${report.done.length === 1 ? 'name' : 'names'}.`)
      else toast.warning(`Renamed ${report.done.length}; ${report.skipped.length} skipped, each with its reason below.`)
      for (const queryKey of [['title'], ['titles'], ['rename-plan', scope, id]]) void queryClient.invalidateQueries({ queryKey })
    },
    onError: (error) => toast.error(error.message),
  })

  const all = plans.data ?? []
  const steps = all.flatMap((plan) => plan.steps)
  const doable = steps.filter((step) => !step.problem).length

  return (
    <div className="grid gap-3 text-sm">
      <p className="text-muted-foreground">
        AlphaReign names folders and files a little differently now (a colon in a title is “ - ”). Files already on disk keep their old names until you rename
        them here. Nothing is overwritten: a name that is taken is skipped and said. Plex and Jellyfin see the new names at their next scan.
      </p>
      {!looking && (
        <div>
          <Button variant="outline" size="sm" onClick={() => (setReport(null), setLooking(true))}>
            <PenLineIcon /> Rename to the current naming…
          </Button>
        </div>
      )}
      {looking && plans.isPending && <p className="text-muted-foreground">Working out the new names…</p>}
      {looking && plans.isError && <p className="text-destructive">The new names could not be worked out: {plans.error.message}</p>}
      {looking && plans.isSuccess && (
        <>
          {steps.length === 0 ? (
            <p>Everything already has the current names.</p>
          ) : (
            <div className="max-h-96 overflow-y-auto rounded-lg border border-border/60 p-3">
              {all.map((plan) => (
                <section key={plan.titleId} className="mb-2 last:mb-0">
                  {scope === 'library' && <h4 className="font-medium">{plan.titleName}</h4>}
                  <ul className="divide-y divide-border/40">
                    {plan.steps.map((step) => (
                      <Step key={`${step.kind}:${step.from}`} step={step} />
                    ))}
                  </ul>
                </section>
              ))}
            </div>
          )}
          <div className="flex flex-wrap gap-2">
            {doable > 0 && (
              <Button size="sm" disabled={rename.isPending} onClick={() => rename.mutate()}>
                {rename.isPending ? <Loader2Icon className="animate-spin" /> : <CheckIcon />} Rename {doable} {doable === 1 ? 'name' : 'names'}
              </Button>
            )}
            <Button variant="ghost" size="sm" disabled={rename.isPending} onClick={() => setLooking(false)}>
              {steps.length === 0 ? 'Close' : 'Cancel'}
            </Button>
          </div>
        </>
      )}
      {report && (
        <div className="rounded-lg border border-border/60 p-3">
          <p>
            Renamed {report.done.length}
            {report.skipped.length > 0 ? `, skipped ${report.skipped.length}:` : '.'}
          </p>
          {report.skipped.length > 0 && (
            <ul className="divide-y divide-border/40">
              {report.skipped.map((step) => (
                <Step key={`${step.kind}:${step.from}`} step={step} />
              ))}
            </ul>
          )}
        </div>
      )}
    </div>
  )
}
