import { useQuery } from '@tanstack/react-query'
import { useId } from 'react'

import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { Label } from '@/components/ui/label'
import { useSavePreferences } from '@/hooks/use-preferences'
import { useStreaming } from '@/hooks/use-streaming'
import { api } from '@/lib/api'
import { SKIP_CHOICES, SKIP_KINDS, type SkipChoice } from '@/lib/skipping'
import { selectClass } from '@/lib/styles'

/** Whether the recap, intro, credits and preview are skipped: never, with a button, or by itself. */
export function SkipCard() {
  const id = useId()
  const streaming = useStreaming()
  const preferences = useQuery({ queryKey: ['preferences'], queryFn: api.preferences, staleTime: Infinity })
  const save = useSavePreferences()
  if (!streaming) return null
  return (
    <Card className="bg-card/60 backdrop-blur">
      <CardHeader>
        <CardTitle>Skipping</CardTitle>
        <CardDescription>
          What the player does with these parts of an episode, on every device of yours. Ask shows a button; Always skips by itself and shows a way back. Not every
          episode has them.
        </CardDescription>
      </CardHeader>
      <CardContent className="grid gap-4">
        {SKIP_KINDS.map(({ kind, name, help }) => (
          <div key={kind} className="flex items-center justify-between gap-4">
            <div className="min-w-0 flex-1">
              <Label htmlFor={`${id}-${kind}`}>{name}</Label>
              <p className="text-xs text-muted-foreground">{help}</p>
            </div>
            <select
              id={`${id}-${kind}`}
              className={`${selectClass} w-32 shrink-0`}
              value={preferences.data?.preferences.skip?.[kind] ?? 'ask'}
              disabled={save.isPending || !preferences.data}
              onChange={(e) => save.mutate({ skip: { [kind]: e.target.value as SkipChoice } })}
            >
              {SKIP_CHOICES.map((c) => (
                <option key={c.value} value={c.value}>
                  {c.name}
                </option>
              ))}
            </select>
          </div>
        ))}
      </CardContent>
    </Card>
  )
}
