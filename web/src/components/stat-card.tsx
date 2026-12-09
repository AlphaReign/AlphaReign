import type { ReactNode } from 'react'
import { Badge } from '@/components/ui/badge'
import { Card, CardDescription, CardFooter, CardHeader, CardTitle } from '@/components/ui/card'
import { Skeleton } from '@/components/ui/skeleton'

/**
 * One number with what it means: a small label, a badge at the top right, the number in
 * large type, then a line that says what is going on and a quieter line of detail.
 */
export function StatCard({ label, value, badge, note, detail }: { label: string; value?: string; badge?: ReactNode; note?: ReactNode; detail?: ReactNode }) {
  return (
    <Card className="bg-card shadow-xs">
      <CardHeader>
        {/* The badge shares its line with the label only, so the number below has the whole width. */}
        <div className="flex items-center justify-between gap-2">
          <CardDescription>{label}</CardDescription>
          {badge && (
            <Badge variant="outline" className="hidden shrink-0 gap-1 sm:inline-flex">
              {badge}
            </Badge>
          )}
        </div>
        <CardTitle className="text-2xl font-semibold break-words tabular-nums sm:text-3xl">{value ?? <Skeleton className="h-8 w-28" />}</CardTitle>
      </CardHeader>
      {(note || detail) && (
        <CardFooter className="flex-col items-start gap-1 text-xs sm:text-sm">
          {note && <div className="flex items-center gap-2 font-medium">{note}</div>}
          {detail && <div className="text-muted-foreground">{detail}</div>}
        </CardFooter>
      )}
    </Card>
  )
}

/** Four stat cards in a row on a wide screen, two beside each other on a narrower one. */
export function StatRow({ children }: { children: ReactNode }) {
  return <div className="grid grid-cols-2 gap-3 sm:gap-4 xl:grid-cols-4">{children}</div>
}
