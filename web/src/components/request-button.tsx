import { useMutation, useQueryClient } from '@tanstack/react-query'
import { CheckIcon, ChevronDownIcon, Loader2Icon, PlusIcon, SlidersHorizontalIcon } from 'lucide-react'
import { Link, useNavigate } from 'react-router-dom'
import { toast } from 'sonner'
import { Button } from '@/components/ui/button'
import { DropdownMenu, DropdownMenuContent, DropdownMenuGroup, DropdownMenuItem, DropdownMenuLabel, DropdownMenuTrigger } from '@/components/ui/dropdown-menu'
import { LibrarySelect } from '@/components/library-select'
import { useLibraryChoice } from '@/hooks/use-library-choice'
import { useRequestTitle } from '@/hooks/use-request'
import { api, type LibraryKind, type SearchResult } from '@/lib/api'

/** Request a movie or a series from a search result. An admin can also add it first, to change its settings. */
export function RequestButton({ result, isAdmin }: { result: SearchResult; isAdmin: boolean }) {
  const request = useRequestTitle()
  const navigate = useNavigate()
  const queryClient = useQueryClient()
  // With several libraries of this kind (Movies and Kids Movies), the person says where a new title goes.
  const library = useLibraryChoice(result.kind as LibraryKind)
  // Add puts the title in the catalogue and opens it, so its settings can be changed before it is requested.
  const add = useMutation({
    mutationFn: () => api.addTitle({ tmdbId: result.tmdbId ?? 0, kind: result.kind, libraryId: library.libraryId }),
    onSuccess: ({ title }) => {
      for (const queryKey of [['titles'], ['search'], ['home']]) void queryClient.invalidateQueries({ queryKey })
      navigate(`/titles/${title.id}?setup=1`)
    },
    onError: (error) => toast.error(error.message),
  })
  // Once a title is wanted, downloading or on disk there is nothing more to ask for here.
  const busy = result.state !== null && !['not_on_disk', 'deleted', 'unavailable'].includes(result.state)
  if (busy && result.titleId) {
    return (
      <Button variant="secondary" size="sm" className="w-full" render={<Link to={`/titles/${result.titleId}`} />}>
        <CheckIcon /> In progress
      </Button>
    )
  }
  const working = request.isPending || add.isPending
  const target = result.titleId ? { titleId: result.titleId } : { tmdbId: result.tmdbId, kind: result.kind, libraryId: library.libraryId }
  return (
    <div className="flex flex-wrap gap-1.5">
      {!result.titleId && library.hasChoice && (
        <LibrarySelect
          label={`Library for ${result.name}`}
          options={library.options}
          value={library.libraryId}
          onChange={library.setLibraryId}
          disabled={working}
        />
      )}
      <Button size="sm" className="min-w-fit flex-1" disabled={working} onClick={() => request.mutate(target)}>
        {request.isPending ? <Loader2Icon className="animate-spin" /> : <PlusIcon />}
        {result.state === 'deleted' ? 'Request again' : 'Request'}
      </Button>
      {result.kind !== 'movie' && (
        <DropdownMenu>
          <DropdownMenuTrigger
            render={
              <Button size="sm" variant="secondary" className="px-2" aria-label={`More ways to request ${result.name}`} disabled={working}>
                <ChevronDownIcon />
              </Button>
            }
          />
          <DropdownMenuContent align="end" className="w-64">
            <DropdownMenuGroup>
              <DropdownMenuLabel>Request {result.name}</DropdownMenuLabel>
              <DropdownMenuItem onClick={() => request.mutate(target)}>Every episode</DropdownMenuItem>
              <DropdownMenuItem onClick={() => request.mutate({ ...target, scope: { onlyNew: true } })}>Only episodes that air from today</DropdownMenuItem>
            </DropdownMenuGroup>
          </DropdownMenuContent>
        </DropdownMenu>
      )}
      {isAdmin &&
        (result.titleId ? (
          <Button
            variant="outline"
            size="sm"
            className="min-w-fit flex-1"
            title="Change its settings before you request it"
            render={<Link to={`/titles/${result.titleId}?setup=1`} />}
          >
            <SlidersHorizontalIcon /> Set up
          </Button>
        ) : (
          <Button
            variant="outline"
            size="sm"
            className="min-w-fit flex-1"
            title="Add it without requesting, to change its settings first"
            disabled={working}
            onClick={() => add.mutate()}
          >
            {add.isPending ? <Loader2Icon className="animate-spin" /> : <SlidersHorizontalIcon />} Add
          </Button>
        ))}
    </div>
  )
}
