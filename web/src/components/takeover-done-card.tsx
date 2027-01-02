import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { CircleCheckIcon, ListTodoIcon, Loader2Icon } from 'lucide-react'
import { useState } from 'react'
import { toast } from 'sonner'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { api, type TakeoverReport } from '@/lib/api'
import { formatBytes } from '@/lib/format'
import { REPORT_ROWS, mayStayText, openText } from '@/lib/takeover-go'

const when = (seconds: number) => new Date(seconds * 1000).toLocaleString(undefined, { dateStyle: 'medium', timeStyle: 'short' })

/** What was planned, beside what was done. */
function Report({ report }: { report: TakeoverReport }) {
  return (
    <div className="overflow-x-auto">
      <table className="w-full text-sm">
        <thead>
          <tr className="text-left text-xs text-muted-foreground">
            <th className="py-1 pr-3 font-medium">Files</th>
            <th className="py-1 pr-3 text-right font-medium">Planned</th>
            <th className="py-1 text-right font-medium">Done</th>
          </tr>
        </thead>
        <tbody className="divide-y divide-border/60">
          {report.files.map((row) => (
            <tr key={row.what} className="align-top">
              <th scope="row" className="py-2 pr-3 text-left font-normal">
                {REPORT_ROWS[row.what].name}
                {openText(row) && <span className="block text-xs text-muted-foreground">{openText(row)}</span>}
              </th>
              <td className="py-2 pr-3 text-right tabular-nums">{row.planned.toLocaleString()}</td>
              <td className="py-2 text-right tabular-nums">{row.done.toLocaleString()}</td>
            </tr>
          ))}
        </tbody>
      </table>
      <p className="mt-1 text-xs text-muted-foreground">
        {(report.states.done ?? 0).toLocaleString()} of {report.titles.toLocaleString()} {report.titles === 1 ? 'title' : 'titles'} taken over, begun{' '}
        {when(report.begun)}
        {report.finished && `, through ${when(report.finished)}`}.
      </p>
    </div>
  )
}

/** Moving over, part 4: whether the old apps are still needed (docs/takeover.md). */
export function TakeoverDoneCard() {
  const queryClient = useQueryClient()
  const [earlier, setEarlier] = useState(false)
  const status = useQuery({ queryKey: ['takeover-done'], queryFn: api.takeoverDone })
  const stay = useMutation({
    mutationFn: api.takeoverMayStay,
    onSuccess: (now) => queryClient.setQueryData(['takeover-done'], now),
    onError: (error: Error) => toast.error(error.message),
  })
  if (!status.data || status.data.state === 'none') return null
  const { state, since, left, stays, goesLater, waitsForRoom, apps, players, report, told } = status.data
  const done = state === 'done'
  return (
    <Card>
      <CardHeader>
        <CardTitle className="flex items-center gap-2">
          {done ? <CircleCheckIcon className="size-5 shrink-0 text-emerald-600 dark:text-emerald-400" /> : <ListTodoIcon className="size-5 shrink-0" />}
          {done ? 'The takeover is done' : report ? 'Almost done' : 'What is left until it is done'}
        </CardTitle>
        <CardDescription>
          {done
            ? `AlphaReign looks after everything that came in${since ? `, since ${when(since)}` : ''}. What it still looks for comes by itself, and nothing waits for you.`
            : 'AlphaReign says when Sonarr and Radarr are not needed any more. Until then this is left:'}
        </CardDescription>
      </CardHeader>
      <CardContent className="grid gap-5">
        {left.length > 0 && (
          <ul className="grid gap-2">
            {left.map((one) => (
              <li key={one.kind} className="min-w-0 rounded-lg border border-border/60 px-3 py-2 text-sm">
                <p className="font-medium break-words">{one.what}</p>
                {one.some.length > 0 && (
                  <ul className="mt-1 grid gap-0.5 text-xs break-words text-muted-foreground">
                    {one.some.map((name) => (
                      <li key={name}>{name}</li>
                    ))}
                    {one.many > one.some.length && <li>and {(one.many - one.some.length).toLocaleString()} more</li>}
                  </ul>
                )}
                <p className="mt-1 text-xs break-words">{one.todo}</p>
                {one.mayStay && (
                  <Button
                    variant="ghost"
                    size="sm"
                    className="mt-1 -ml-2 h-auto py-1 text-xs whitespace-normal"
                    disabled={stay.isPending}
                    onClick={() => stay.mutate(one.kind)}
                  >
                    {stay.isPending && stay.variables === one.kind && <Loader2Icon className="animate-spin" />} {mayStayText(one)}
                  </Button>
                )}
              </li>
            ))}
          </ul>
        )}
        {stays > 0 && (
          <p className="text-sm text-muted-foreground">
            {stays.toLocaleString()} {stays === 1 ? 'file stays' : 'files stay'} left alone, as you chose: just-in-time would delete{' '}
            {stays === 1 ? 'it' : 'them'}.
          </p>
        )}
        {goesLater && (
          <p className="text-sm break-words text-muted-foreground">
            {goesLater.says} ({formatBytes(goesLater.bytes)})
          </p>
        )}
        {waitsForRoom && <p className="text-sm text-muted-foreground">{waitsForRoom}</p>}
        {apps.length > 0 && (
          <section aria-labelledby="done-apps">
            <h3 id="done-apps" className="text-sm font-medium">
              The old apps
            </h3>
            <ul className="mt-2 grid gap-2">
              {apps.map((app) => (
                <li key={app.sourceId} className="min-w-0 rounded-lg border border-border/60 px-3 py-2 text-sm">
                  <div className="flex flex-wrap items-baseline justify-between gap-x-3">
                    <p className="font-medium break-words">{app.name}</p>
                    {app.kind !== 'shoko' && <span className="text-xs text-muted-foreground">{app.needed ? 'Still needed' : 'Not needed any more'}</span>}
                  </div>
                  <ul className="mt-1 grid gap-1 text-xs break-words text-muted-foreground">
                    {app.says.map((text) => (
                      <li key={text}>{text}</li>
                    ))}
                    {app.off && <li className="text-foreground">{app.off}</li>}
                  </ul>
                </li>
              ))}
            </ul>
          </section>
        )}
        {players.length > 0 && (
          <section aria-labelledby="done-players">
            <h3 id="done-players" className="text-sm font-medium">
              Your media servers
            </h3>
            <ul className="mt-1 grid gap-1 text-sm text-muted-foreground">
              {players.map((player) => (
                <li key={player.name}>{player.says}</li>
              ))}
            </ul>
          </section>
        )}
        {report && (
          <section aria-labelledby="done-report">
            <h3 id="done-report" className="text-sm font-medium">
              What was planned, and what was done
            </h3>
            <div className="mt-2">
              <Report report={report} />
            </div>
          </section>
        )}
        {told.length > 0 && (
          <div>
            <Button variant="ghost" size="sm" aria-expanded={earlier} onClick={() => setEarlier(!earlier)}>
              {earlier
                ? 'Hide the kept reports'
                : told.length === 1
                  ? 'The report as it was when it was done'
                  : `The ${told.length.toLocaleString()} reports as they were`}
            </Button>
            {earlier && (
              <ul className="mt-2 grid gap-4">
                {told.map((one) => (
                  <li key={one.id}>
                    <p className="text-sm font-medium">{when(one.at)}</p>
                    <Report report={one.report} />
                  </li>
                ))}
              </ul>
            )}
          </div>
        )}
      </CardContent>
    </Card>
  )
}
