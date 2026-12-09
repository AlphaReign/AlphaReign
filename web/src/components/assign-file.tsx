import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { Loader2Icon } from 'lucide-react'
import { useState } from 'react'
import { toast } from 'sonner'
import { Button } from '@/components/ui/button'
import { api, type Library } from '@/lib/api'
import { selectClass } from '@/lib/styles'

/** Tie a file the look through the folder did not recognise to a title of the library by hand. */
export function AssignFile({ library, path, onDone, onCancel }: { library: Library; path: string; onDone: () => void; onCancel: () => void }) {
  const queryClient = useQueryClient()
  const titles = useQuery({ queryKey: ['titles'], queryFn: () => api.titles() })
  const [titleId, setTitleId] = useState<number | null>(null)
  const [itemId, setItemId] = useState<number | null>(null)
  const title = useQuery({ queryKey: ['title', titleId], queryFn: () => api.title(titleId ?? 0), enabled: titleId !== null })
  const items = title.data?.title.items ?? []
  // A movie has one item: there is nothing more to choose.
  const only = items.length === 1 ? items[0].id : null
  const chosen = itemId ?? only
  const assign = useMutation({
    mutationFn: () => api.assignFile(library.id, path, chosen ?? 0),
    onSuccess: () => {
      toast.success('The file is tied to the title')
      for (const queryKey of [['titles'], ['title'], ['home'], ['libraries']]) void queryClient.invalidateQueries({ queryKey })
      onDone()
    },
    onError: (error) => toast.error(error.message),
  })
  const inLibrary = (titles.data?.titles ?? []).filter((t) => t.libraryId === library.id).sort((a, b) => a.name.localeCompare(b.name))
  return (
    <div className="mt-1 flex flex-wrap items-center gap-2">
      <select
        aria-label="Title"
        className={`${selectClass} h-8 w-auto max-w-64`}
        value={titleId ?? ''}
        onChange={(e) => {
          setTitleId(e.target.value === '' ? null : Number(e.target.value))
          setItemId(null)
        }}
      >
        <option value="">{inLibrary.length === 0 ? 'No titles in this library yet' : 'Choose the title…'}</option>
        {inLibrary.map((t) => (
          <option key={t.id} value={t.id}>
            {t.name}
            {t.year ? ` (${t.year})` : ''}
          </option>
        ))}
      </select>
      {titleId !== null && items.length > 1 && (
        <select
          aria-label="Episode or album"
          className={`${selectClass} h-8 w-auto max-w-64`}
          value={itemId ?? ''}
          onChange={(e) => setItemId(e.target.value === '' ? null : Number(e.target.value))}
        >
          <option value="">Choose…</option>
          {items.map((item) => (
            <option key={item.id} value={item.id} disabled={item.state === 'on_disk' || item.state === 'watched'}>
              {item.seasonNumber !== null && item.episodeNumber !== null
                ? `S${String(item.seasonNumber).padStart(2, '0')}E${String(item.episodeNumber).padStart(2, '0')} ${item.name ?? ''}`
                : (item.name ?? 'Item')}
            </option>
          ))}
        </select>
      )}
      <Button size="sm" disabled={chosen === null || assign.isPending} onClick={() => assign.mutate()}>
        {assign.isPending && <Loader2Icon className="animate-spin" />} Tie the file to it
      </Button>
      <Button variant="ghost" size="sm" onClick={onCancel}>
        Cancel
      </Button>
      {inLibrary.length === 0 && <span>Add the title in Discover first.</span>}
    </div>
  )
}
