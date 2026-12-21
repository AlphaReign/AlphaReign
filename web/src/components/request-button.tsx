import { type InfiniteData, useMutation, useQueryClient } from '@tanstack/react-query'
import { CheckIcon, ChevronDownIcon, Loader2Icon, PlusIcon, SlidersHorizontalIcon } from 'lucide-react'
import { useState } from 'react'
import { Link } from 'react-router-dom'
import { toast } from 'sonner'
import { Button } from '@/components/ui/button'
import { DropdownMenu, DropdownMenuContent, DropdownMenuGroup, DropdownMenuItem, DropdownMenuLabel, DropdownMenuTrigger } from '@/components/ui/dropdown-menu'
import { LibrarySelect } from '@/components/library-select'
import { useLibraryChoice } from '@/hooks/use-library-choice'
import { useRequestTitle } from '@/hooks/use-request'
import { api, type LibraryKind, type SearchPage, type SearchResult } from '@/lib/api'
import { cardActions, markAdded } from '@/lib/discover-card'

/**
 * Request a movie or a series from a search result. An admin can also add it to the library
 * without requesting it: the card stays where it is and then offers View, so a person can add
 * several titles from a list and see to them later.
 */
export function RequestButton({
  result,
  isAdmin,
  onAdded,
}: {
  result: SearchResult
  isAdmin: boolean
  /** Told the TMDB id of a title once it is added, so the list keeps it. */
  onAdded?: (tmdbId: number) => void
}) {
  const request = useRequestTitle()
  const queryClient = useQueryClient()
  // With several libraries of this kind (Movies and Kids Movies), the person says where a new title goes.
  const library = useLibraryChoice(result.kind as LibraryKind)
  const [added, setAdded] = useState<{ titleId: number; library: string | null } | null>(null)
  const add = useMutation({
    mutationFn: () => api.addTitle({ tmdbId: result.tmdbId ?? 0, kind: result.kind, libraryId: library.libraryId }),
    onSuccess: ({ title }) => {
      const where = library.options.find((option) => option.id === (title.libraryId ?? library.libraryId))?.name ?? null
      setAdded({ titleId: title.id, library: library.hasChoice ? where : null })
      if (result.tmdbId) {
        const tmdbId = result.tmdbId
        // The cards of the lists are marked in place, not loaded again: the card stays where it is.
        queryClient.setQueriesData<InfiniteData<SearchPage>>({ queryKey: ['search'] }, (data) => markAdded(data, result.kind, tmdbId, title.id))
        onAdded?.(tmdbId)
      }
      for (const queryKey of [['titles'], ['home'], ['watch-home']]) void queryClient.invalidateQueries({ queryKey })
      toast.success(where ? `Added ${result.name} to ${where}` : `Added ${result.name}`)
    },
  })
  const titleId = result.titleId ?? added?.titleId ?? null
  const actions = cardActions({ titleId, state: result.state ?? (titleId ? 'not_on_disk' : null) }, isAdmin)
  if (add.isPending) {
    return (
      <p className="flex h-8 items-center justify-center gap-1.5 text-sm text-muted-foreground" role="status">
        <Loader2Icon className="size-4 animate-spin" /> Adding…
      </p>
    )
  }
  const working = request.isPending || add.isPending
  const target = titleId ? { titleId } : { tmdbId: result.tmdbId, kind: result.kind, libraryId: library.libraryId }
  return (
    <div className="flex flex-wrap gap-1.5">
      {actions.view && (
        <Button variant="secondary" size="sm" className="min-w-fit flex-1" render={<Link to={actions.view} />}>
          <CheckIcon /> View
        </Button>
      )}
      {!titleId && library.hasChoice && (
        <LibrarySelect
          label={`Library for ${result.name}`}
          options={library.options}
          value={library.libraryId}
          onChange={library.setLibraryId}
          disabled={working}
        />
      )}
      {actions.request && (
        <Button
          size="sm"
          className="min-w-fit flex-1"
          disabled={working}
          onClick={() => {
            if (result.tmdbId) onAdded?.(result.tmdbId)
            request.mutate(target)
          }}
        >
          {request.isPending ? <Loader2Icon className="animate-spin" /> : <PlusIcon />}
          {result.state === 'deleted' ? 'Request again' : 'Request'}
        </Button>
      )}
      {actions.request && result.kind !== 'movie' && (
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
              <DropdownMenuItem
                onClick={() => {
                  if (result.tmdbId) onAdded?.(result.tmdbId)
                  request.mutate(target)
                }}
              >
                Every episode
              </DropdownMenuItem>
              <DropdownMenuItem
                onClick={() => {
                  if (result.tmdbId) onAdded?.(result.tmdbId)
                  request.mutate({ ...target, scope: { onlyNew: true } })
                }}
              >
                Only episodes that air from today
              </DropdownMenuItem>
            </DropdownMenuGroup>
          </DropdownMenuContent>
        </DropdownMenu>
      )}
      {actions.add && (
        <Button
          variant="outline"
          size="sm"
          className="min-w-fit flex-1"
          title="Put it in the library without requesting it; see to it later"
          disabled={working}
          onClick={() => add.mutate()}
        >
          <SlidersHorizontalIcon /> Add
        </Button>
      )}
      {added?.library && <p className="w-full text-xs text-muted-foreground">Added to {added.library}</p>}
      {add.isError && <p className="w-full text-xs text-destructive">{add.error.message}</p>}
    </div>
  )
}
