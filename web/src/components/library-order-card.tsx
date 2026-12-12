import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { toast } from 'sonner'

import { SortableList } from '@/components/sortable-list'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { api, type Library } from '@/lib/api'

const KIND: Record<Library['kind'], string> = { movie: 'Movies', series: 'Series', anime: 'Anime', music: 'Music' }

/** The admin's default order of the libraries: what everyone sees until they choose their own. */
export function LibraryOrderCard() {
  const queryClient = useQueryClient()
  const list = useQuery({ queryKey: ['libraries', 'default-order'], queryFn: api.librariesInDefaultOrder })
  const save = useMutation({
    mutationFn: (next: Library[]) => api.setLibraryOrder(next.map((l) => l.id)),
    onMutate: (next) => queryClient.setQueryData(['libraries', 'default-order'], { libraries: next }),
    onSuccess: () => {
      for (const queryKey of [['libraries'], ['watch-home'], ['home']]) void queryClient.invalidateQueries({ queryKey })
    },
    onError: (error) => {
      toast.error(error.message)
      void queryClient.invalidateQueries({ queryKey: ['libraries', 'default-order'] })
    },
  })
  const libraries = list.data?.libraries ?? []
  if (libraries.length < 2) return null
  return (
    <Card className="bg-card/60 backdrop-blur">
      <CardHeader>
        <CardTitle>Order of the libraries</CardTitle>
        <CardDescription>
          The order everyone sees on Home, on the Library page and in every list of libraries, until they choose their own in My settings. Drag a library by its
          handle, or use the arrows.
        </CardDescription>
      </CardHeader>
      <CardContent>
        <SortableList
          items={libraries}
          id={(l) => l.id}
          name={(l) => l.name}
          disabled={save.isPending}
          onChange={(next) => save.mutate(next)}
          render={(l) => (
            <span className="flex items-baseline gap-2 text-sm">
              <span className="truncate font-medium">{l.name}</span>
              <span className="text-xs text-muted-foreground">{KIND[l.kind]}</span>
            </span>
          )}
        />
      </CardContent>
    </Card>
  )
}
