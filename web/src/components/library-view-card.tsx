import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { RotateCcwIcon } from 'lucide-react'
import { toast } from 'sonner'

import { SortableList } from '@/components/sortable-list'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { Switch } from '@/components/ui/switch'
import { useSavePreferences } from '@/hooks/use-preferences'
import { api, type Library } from '@/lib/api'

/**
 * The person's libraries: their order (dragged, or with the arrows; the admin's order until they
 * choose their own) and, for each, whether it is part of "All libraries" and the home. One
 * switched off still opens when chosen.
 */
export function LibraryViewCard() {
  const queryClient = useQueryClient()
  const libraries = useQuery({ queryKey: ['libraries'], queryFn: api.libraries })
  const preferences = useQuery({ queryKey: ['preferences'], queryFn: api.preferences, staleTime: Infinity })
  const savePreferences = useSavePreferences()
  const list = (libraries.data?.libraries ?? []).filter((l) => l.kind !== 'music')
  const ownOrder = (preferences.data?.preferences.libraryOrder ?? []).length > 0
  const refresh = () => {
    for (const queryKey of [['libraries'], ['watch-home'], ['home']]) void queryClient.invalidateQueries({ queryKey })
  }
  const save = useMutation({
    mutationFn: api.setLibraryView,
    onSuccess: refresh,
    onError: (error) => toast.error(error.message),
  })
  const order = (next: Library[] | null) => {
    if (next) queryClient.setQueryData(['libraries'], { libraries: [...next, ...(libraries.data?.libraries ?? []).filter((l) => l.kind === 'music')] })
    savePreferences.mutate({ libraryOrder: next ? next.map((l) => l.id) : [] }, { onSuccess: refresh })
  }
  if (list.length < 2) return null
  const hidden = list.filter((l) => l.shownInAll === false).map((l) => l.id)
  return (
    <Card className="bg-card/60 backdrop-blur">
      <CardHeader>
        <CardTitle>Libraries</CardTitle>
        <CardDescription>
          Their order on Home and on the Library page: drag a library by its handle, or use the arrows. A library switched off is left out of All libraries and
          of the home; it opens when you choose it.
        </CardDescription>
      </CardHeader>
      <CardContent className="grid gap-3">
        <SortableList
          items={list}
          id={(l) => l.id}
          name={(l) => l.name}
          disabled={savePreferences.isPending}
          onChange={(next) => order(next)}
          render={(library) => {
            const shown = !hidden.includes(library.id)
            return (
              <label className="flex min-w-0 flex-wrap items-center gap-x-3 gap-y-1 text-sm">
                <Switch
                  checked={shown}
                  disabled={save.isPending}
                  onCheckedChange={(on) => save.mutate(on ? hidden.filter((id) => id !== library.id) : [...hidden, library.id])}
                />
                <span className="truncate font-medium">{library.name}</span>
                <span className="text-xs text-muted-foreground">{shown ? 'in All libraries and on Home' : 'only when chosen'}</span>
              </label>
            )
          }}
        />
        <p className="flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
          {ownOrder ? 'This is your own order.' : 'This is the server’s order.'}
          {ownOrder && (
            <Button variant="ghost" size="sm" disabled={savePreferences.isPending} onClick={() => order(null)}>
              <RotateCcwIcon /> Use the default order
            </Button>
          )}
        </p>
      </CardContent>
    </Card>
  )
}
