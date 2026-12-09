import type { LucideIcon } from 'lucide-react'
import type { ReactNode } from 'react'

export function PageHeader({ title, description, actions }: { title: string; description?: string; actions?: ReactNode }) {
  return (
    // The page's name is in the bar at the top; here are only the line that explains the page and its actions.
    <div className="mb-6 flex flex-wrap items-center justify-between gap-4">
      <div>
        <h2 className="sr-only">{title}</h2>
        {description && <p className="text-sm text-muted-foreground">{description}</p>}
      </div>
      {actions}
    </div>
  )
}

/** Shown where a list has nothing in it yet. Says what will appear and what to do. */
export function EmptyState({ icon: Icon, title, children }: { icon: LucideIcon; title: string; children: ReactNode }) {
  return (
    <div className="flex flex-col items-center justify-center rounded-2xl border border-dashed border-border/70 bg-card/30 px-6 py-16 text-center">
      <div className="mb-4 flex size-12 items-center justify-center rounded-xl bg-primary/10 text-primary">
        <Icon className="size-6" />
      </div>
      <h2 className="text-lg font-medium">{title}</h2>
      <div className="mt-1 max-w-md text-sm text-muted-foreground">{children}</div>
    </div>
  )
}
