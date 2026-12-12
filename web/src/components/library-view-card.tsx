import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { toast } from 'sonner'

import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { Switch } from '@/components/ui/switch'
import { api } from '@/lib/api'

/**
 * Which of the person's libraries are part of "All libraries" and the home. One switched off still
 * opens when chosen on the Library page; what the person is watching from it stays on the home.
 */
export function LibraryViewCard() {
  const queryClient = useQueryClient()
  const libraries = useQuery({ queryKey: ['libraries'], queryFn: api.libraries })
  const list = (libraries.data?.libraries ?? []).filter((l) => l.kind !== 'music')
  const save = useMutation({
    mutationFn: api.setLibraryView,
    onSuccess: () => {
      for (const queryKey of [['libraries'], ['watch-home'], ['home']]) void queryClient.invalidateQueries({ queryKey })
    },
    onError: (error) => toast.error(error.message),
  })
  if (list.length < 2) return null
  const hidden = list.filter((l) => l.shownInAll === false).map((l) => l.id)
  return (
    <Card className="bg-card/60 backdrop-blur">
      <CardHeader>
        <CardTitle>Libraries</CardTitle>
        <CardDescription>
          A library switched off is left out of All libraries and of the home: it opens only when you choose it on the Library page. What you are watching from
          it still shows in Continue watching and Next up.
        </CardDescription>
      </CardHeader>
      <CardContent>
        <ul className="grid gap-3 sm:grid-cols-2">
          {list.map((library) => {
            const shown = !hidden.includes(library.id)
            return (
              <li key={library.id}>
                <label className="flex items-center gap-3 text-sm">
                  <Switch
                    checked={shown}
                    disabled={save.isPending}
                    onCheckedChange={(on) => save.mutate(on ? hidden.filter((id) => id !== library.id) : [...hidden, library.id])}
                  />
                  <span className="font-medium">{library.name}</span>
                  <span className="text-xs text-muted-foreground">{shown ? 'in All libraries and on Home' : 'only when chosen'}</span>
                </label>
              </li>
            )
          })}
        </ul>
      </CardContent>
    </Card>
  )
}
