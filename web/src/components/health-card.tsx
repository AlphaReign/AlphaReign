import { useQuery } from '@tanstack/react-query'
import { CircleAlertIcon, TriangleAlertIcon } from 'lucide-react'
import { Link } from 'react-router-dom'
import { api } from '@/lib/api'

/** What is wrong or missing in this install, each with what to do. Nothing shows when all is well. */
export function HealthCard() {
  const health = useQuery({ queryKey: ['health'], queryFn: api.health, refetchInterval: 5 * 60_000 })
  const problems = health.data?.problems ?? []
  if (problems.length === 0) return null
  return (
    <section aria-label="Things to look at" className="mb-8 grid gap-2">
      {problems.map((problem) => {
        const error = problem.level === 'error'
        const Icon = error ? CircleAlertIcon : TriangleAlertIcon
        return (
          <div
            key={problem.message}
            role={error ? 'alert' : 'status'}
            className={`flex items-start gap-3 rounded-xl border px-4 py-3 text-sm ${error ? 'border-destructive/40 bg-destructive/10' : 'border-amber-500/40 bg-amber-500/10'}`}
          >
            <Icon className={`mt-0.5 size-4 shrink-0 ${error ? 'text-destructive' : 'text-amber-600 dark:text-amber-400'}`} aria-hidden />
            <p className="min-w-0 flex-1">
              {problem.message}{' '}
              {problem.link ? (
                <Link to={problem.link} className="font-medium underline-offset-4 hover:underline">
                  {problem.fix}
                </Link>
              ) : problem.settingsTab ? (
                <Link to={`/settings?tab=${problem.settingsTab}`} className="font-medium underline-offset-4 hover:underline">
                  {problem.fix}
                </Link>
              ) : (
                <span className="text-muted-foreground">{problem.fix}</span>
              )}
            </p>
          </div>
        )
      })}
    </section>
  )
}
