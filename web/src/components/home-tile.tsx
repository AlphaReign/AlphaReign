import { useMutation, useQueryClient } from '@tanstack/react-query'
import { EllipsisIcon, EyeIcon, InfoIcon, PlayIcon, RotateCcwIcon, XIcon } from 'lucide-react'
import { Link, useNavigate } from 'react-router-dom'
import { toast } from 'sonner'

import { Poster } from '@/components/media'
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuGroup,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu'
import { api, type HomeTile } from '@/lib/api'
import { clock, episodeLabel, notHereYet, tileLink, titlePage } from '@/lib/home-tile-utils'

/** Everything a tile can do, in a menu that opens with a click, a tap or the keyboard. */
function TileMenu({ tile }: { tile: HomeTile }) {
  const navigate = useNavigate()
  const queryClient = useQueryClient()
  const label = episodeLabel(tile)
  const plays = tile.playable && tile.itemId !== null
  const refresh = () => {
    for (const queryKey of [['watch-home'], ['home'], ['title'], ['title-play'], ['watched'], ['play-position']])
      void queryClient.invalidateQueries({ queryKey })
  }
  const watched = useMutation({
    mutationFn: () => api.markWatched(tile.itemId as number),
    onSuccess: () => {
      refresh()
      toast.success(`${tile.titleName}${label ? ` ${label}` : ''} is marked watched`)
    },
    onError: (error) => toast.error(error.message),
  })
  const forget = useMutation({
    mutationFn: () => api.clearPosition(tile.itemId as number),
    onSuccess: () => {
      refresh()
      toast.success(`${tile.titleName} is no longer in Continue watching`)
    },
    onError: (error) => toast.error(error.message),
  })
  const startOver = tileLink(tile, true)
  return (
    <DropdownMenu>
      <DropdownMenuTrigger
        render={
          <button
            type="button"
            aria-label={`More for ${tile.titleName}${label ? ` ${label}` : ''}`}
            className="absolute top-1.5 right-1.5 flex size-8 items-center justify-center rounded-full bg-black/65 text-white outline-none ring-ring transition hover:bg-black/85 focus-visible:ring-2"
          >
            <EllipsisIcon className="size-4" />
          </button>
        }
      />
      <DropdownMenuContent align="end" className="w-auto min-w-56 whitespace-nowrap">
        <DropdownMenuGroup>
          {plays && (
            <DropdownMenuItem onClick={() => navigate(tileLink(tile))}>
              <PlayIcon /> {tile.position > 0 ? `Resume from ${clock(tile.position)}` : label ? `Play ${label}` : 'Play'}
            </DropdownMenuItem>
          )}
          {plays && tile.position > 0 && (
            <DropdownMenuItem onClick={() => navigate(startOver)}>
              <RotateCcwIcon /> Play from the start
            </DropdownMenuItem>
          )}
          <DropdownMenuItem onClick={() => navigate(titlePage(tile))}>
            <InfoIcon /> {tile.titleKind === 'movie' ? 'Go to movie' : label ? `Go to series (${label})` : 'Go to series'}
          </DropdownMenuItem>
        </DropdownMenuGroup>
        {tile.itemId !== null && (tile.playable || tile.position > 0) && (
          <>
            <DropdownMenuSeparator />
            <DropdownMenuGroup>
              <DropdownMenuItem disabled={watched.isPending} onClick={() => watched.mutate()}>
                <EyeIcon /> Mark watched
              </DropdownMenuItem>
              {tile.position > 0 && (
                <DropdownMenuItem disabled={forget.isPending} onClick={() => forget.mutate()}>
                  <XIcon /> Remove from Continue watching
                </DropdownMenuItem>
              )}
            </DropdownMenuGroup>
          </>
        )}
      </DropdownMenuContent>
    </DropdownMenu>
  )
}

/**
 * A tile: the picture plays (or resumes) when there is something to play, else opens the title;
 * the name under it always opens the title's page; the round button in the corner opens the rest
 * (play from the start, go to the series or movie, mark watched, remove from Continue watching).
 * Nothing needs hovering: the play mark and the button are always shown, for touch screens.
 */
/** `wide`: as wide as its place in a grid. */
export function HomeTileCard({ tile, wide }: { tile: HomeTile; wide?: boolean }) {
  const label = episodeLabel(tile)
  const waiting = notHereYet(tile)
  const second = label ? `${label}${tile.itemName ? ` · ${tile.itemName}` : ''}` : (tile.note ?? (tile.year ? String(tile.year) : null))
  const plays = tile.playable && tile.itemId !== null
  const action = plays ? (tile.position > 0 ? `Resume ${tile.titleName}` : `Play ${tile.titleName}`) : `Open ${tile.titleName}`
  return (
    <li className={wide ? 'ar-card-visibility min-w-0' : 'w-36 shrink-0'}>
      <div className="group relative">
        <Link to={tileLink(tile)} className="block rounded-xl outline-none ring-ring focus-visible:ring-2" aria-label={`${action}${label ? ` ${label}` : ''}`}>
          <Poster path={tile.posterPath} name={tile.titleName} className={waiting ? 'opacity-60' : undefined} />
          {plays && (
            <span className="absolute bottom-3.5 left-2 flex size-8 items-center justify-center rounded-full bg-black/65 text-white transition group-hover:scale-110 group-hover:bg-primary group-hover:text-primary-foreground">
              <PlayIcon className="size-4 fill-current" />
            </span>
          )}
          {waiting && (
            <span className="absolute inset-x-2 top-11 rounded-md bg-black/75 px-2 py-1 text-center text-[11px] font-medium text-white">{waiting}</span>
          )}
          {tile.progress !== null && tile.progress > 0 && (
            <span className="absolute inset-x-2 bottom-2 h-1 overflow-hidden rounded-full bg-black/50">
              <span className="block h-full bg-primary" style={{ width: `${Math.round(tile.progress * 100)}%` }} />
            </span>
          )}
        </Link>
        <TileMenu tile={tile} />
      </div>
      <Link
        to={titlePage(tile)}
        className="mt-2 block rounded-sm outline-none ring-ring hover:underline focus-visible:ring-2"
        title={`Go to ${tile.titleName}`}
      >
        <p className="truncate text-sm font-medium">{tile.titleName}</p>
        {second && <p className="truncate text-xs text-muted-foreground">{second}</p>}
        {label && tile.note && <p className="truncate text-xs text-muted-foreground">{tile.note}</p>}
      </Link>
    </li>
  )
}

export function HomeTileRow({ heading, tiles }: { heading: string; tiles: HomeTile[] }) {
  if (tiles.length === 0) return null
  return (
    <section className="mb-8">
      <h2 className="mb-3 text-lg font-semibold">{heading}</h2>
      <ul className="flex gap-4 overflow-x-auto pb-2">
        {tiles.map((tile) => (
          <HomeTileCard key={`${tile.titleId}-${tile.itemId ?? 0}`} tile={tile} />
        ))}
      </ul>
    </section>
  )
}
