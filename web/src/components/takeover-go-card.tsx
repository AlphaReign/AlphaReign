import { useInfiniteQuery, useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { CheckIcon, Loader2Icon, PauseIcon, PlayIcon, RefreshCwIcon, SquareIcon, TriangleAlertIcon, Undo2Icon } from 'lucide-react'
import { useState } from 'react'
import { toast } from 'sonner'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { Skeleton } from '@/components/ui/skeleton'
import { api, type AppInTheWay, type GoScope, type GoTitleState, type ListTitle, type TakeoverGo, type TakeoverList } from '@/lib/api'
import { formatBytes } from '@/lib/format'
import { pressing } from '@/lib/press-id'
import {
  TITLE_STATES,
  cannotGoText,
  folderText,
  goButton,
  goText,
  howToLetGo,
  inTheWayText,
  isAtWork,
  mustLetGo,
  oneFirst,
  progress,
  stateName,
} from '@/lib/takeover-go'

const when = (seconds: number) => new Date(seconds * 1000).toLocaleString(undefined, { dateStyle: 'medium', timeStyle: 'short' })

/** Every Go and what waits. While one is at work it is asked again and again. */
function useGo() {
  const page = useQuery({
    queryKey: ['takeover-go'],
    queryFn: api.takeoverGo,
    refetchInterval: (query) => (query.state.data?.goes.some((go) => isAtWork(go)) ? 1500 : false),
  })
  const atWork = !!page.data?.goes.some((go) => isAtWork(go))
  return { page, atWork }
}

/** What a button does, and then the page is read again. */
function usePress<T>(run: (what: T) => Promise<unknown>) {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: run,
    onSuccess: () => {
      for (const key of ['takeover-go', 'takeover-go-titles', 'takeover-done']) void queryClient.invalidateQueries({ queryKey: [key] })
    },
    onError: (error: Error) => toast.error(error.message),
  })
}

/** The apps that are in the way, with how to make them let go; one that does not answer can be said to be off. */
function Apps({ apps, off, onOff }: { apps: AppInTheWay[]; off: number[]; onOff: (off: number[]) => void }) {
  return (
    <ul className="grid gap-2">
      {apps.map((app) => (
        <li key={app.sourceId} className="min-w-0 rounded-lg border border-amber-500/40 bg-amber-500/5 px-3 py-2 text-sm">
          <p className="flex items-start gap-2">
            <TriangleAlertIcon className="mt-0.5 size-4 shrink-0 text-amber-600 dark:text-amber-400" />
            <span className="min-w-0 break-words">{inTheWayText(app)}</span>
          </p>
          {app.answers ? (
            <div className="mt-2 pl-6 text-xs text-muted-foreground">
              <p className="font-medium text-foreground">So that {app.name} lets go of them, and no file is deleted:</p>
              <ol className="mt-1 grid list-decimal gap-1 pl-4">
                {howToLetGo(app.kind).map((step) => (
                  <li key={step}>{step}</li>
                ))}
              </ol>
              <p className="mt-1">AlphaReign writes nothing to {app.name}, and remembers what it waited for.</p>
            </div>
          ) : (
            <label className="mt-2 flex cursor-pointer items-center gap-2 pl-6">
              <input
                type="checkbox"
                className="size-4 accent-primary"
                checked={off.includes(app.sourceId)}
                onChange={(e) => onOff(e.target.checked ? [...off, app.sourceId] : off.filter((id) => id !== app.sourceId))}
              />
              {app.name} is switched off, and stays off
            </label>
          )}
        </li>
      ))}
    </ul>
  )
}

/** Plex and Jellyfin may stay: which folder each of them must have. */
function Players() {
  const players = useQuery({ queryKey: ['takeover-players'], queryFn: api.takeoverPlayers, staleTime: 60_000 })
  if (!players.data || players.data.players.length === 0) return null
  return (
    <section aria-labelledby="go-players">
      <h3 id="go-players" className="text-sm font-medium">
        Your media servers
      </h3>
      <p className="mt-1 text-sm text-muted-foreground">
        They can stay for good. After the moves each is asked to look again, and what was watched stays marked.
      </p>
      <ul className="mt-2 grid gap-2">
        {players.data.players.map((player) => (
          <li key={player.id} className="min-w-0 rounded-lg border border-border/60 px-3 py-2 text-sm">
            <p className="font-medium">{player.name}</p>
            {player.error && <p className="text-xs break-words text-muted-foreground">It cannot be asked now: {player.error}</p>}
            <ul className="mt-1 grid gap-1 text-xs">
              {player.folders.map((folder) => (
                <li key={folder.library} className="flex items-start gap-2">
                  {folder.fits ? (
                    <CheckIcon className="mt-0.5 size-3.5 shrink-0 text-emerald-600 dark:text-emerald-400" />
                  ) : (
                    <TriangleAlertIcon className="mt-0.5 size-3.5 shrink-0 text-amber-600 dark:text-amber-400" />
                  )}
                  <span className="min-w-0 break-words text-muted-foreground">{folderText(player, folder)}</span>
                </li>
              ))}
            </ul>
          </li>
        ))}
      </ul>
    </section>
  )
}

/** Before it: for what, who is in the way, and the one button. */
function Press({ list, waiting, goes }: { list: TakeoverList; waiting: { id: number; name: string; titles: number }[]; goes: TakeoverGo[] }) {
  const [library, setLibrary] = useState<number | null>(null)
  const [off, setOff] = useState<number[]>([])
  const scope: GoScope = library === null ? {} : { libraryId: library }
  const check = useQuery({ queryKey: ['takeover-go-check', list.id, library], queryFn: () => api.checkTakeoverGo(list.id, scope) })
  const [ids] = useState(() => pressing())
  const press = usePress(async () => {
    const pressed = await api.pressTakeoverGo(list.id, scope, off, ids.idFor([list.id, scope, off]))
    ids.answered()
    if (pressed.outcome === 'refused') await check.refetch()
  })
  const all = waiting.reduce((sum, one) => sum + one.titles, 0)
  const { titles, deleted, deletedBytes, deletedWhen, held } = check.data?.ahead ?? { titles: 0, deleted: 0, deletedBytes: 0, deletedWhen: null, held: 0 }
  const notListed = (library === null ? all : (waiting.find((one) => one.id === library)?.titles ?? 0)) - titles
  const first = oneFirst(goes, titles)
  const apps = check.data?.apps ?? []
  const blocked = mustLetGo(apps, off).length > 0
  const choices = [{ id: null, name: 'Everything', titles: all }, ...waiting]
  return (
    <>
      <fieldset>
        <legend className="text-sm font-medium">For what</legend>
        <div className="mt-2 flex flex-wrap gap-2">
          {choices.map((one) => (
            <label
              key={one.id ?? 'all'}
              className={`flex cursor-pointer items-center gap-2 rounded-lg border px-3 py-2 text-sm ${library === one.id ? 'border-primary bg-primary/5' : 'border-border/60'}`}
            >
              <input type="radio" name="go-scope" className="size-4 accent-primary" checked={library === one.id} onChange={() => setLibrary(one.id)} />
              <span>
                {one.name}{' '}
                <span className="text-xs text-muted-foreground">
                  {one.titles.toLocaleString()} {one.titles === 1 ? 'title' : 'titles'}
                </span>
              </span>
            </label>
          ))}
        </div>
        {first && <p className="mt-2 text-sm">{first}</p>}
      </fieldset>
      <section aria-labelledby="go-apps">
        <div className="flex items-center justify-between gap-3">
          <h3 id="go-apps" className="text-sm font-medium">
            The old apps
          </h3>
          <Button variant="ghost" size="sm" disabled={check.isFetching} onClick={() => void check.refetch()}>
            {check.isFetching ? <Loader2Icon className="animate-spin" /> : <RefreshCwIcon />} Ask them again
          </Button>
        </div>
        {check.isPending && <Skeleton className="mt-2 h-10 w-full" />}
        {check.isError && <p className="mt-2 text-sm break-words text-destructive">{check.error.message}</p>}
        {check.data && apps.length === 0 && (
          <p className="mt-1 flex items-center gap-2 text-sm text-muted-foreground">
            <CheckIcon className="size-4 shrink-0 text-emerald-600 dark:text-emerald-400" /> None of them looks after these titles any more.
          </p>
        )}
        {apps.length > 0 && (
          <div className="mt-2">
            <Apps apps={apps} off={off} onOff={setOff} />
          </div>
        )}
      </section>
      <Players />
      <div className="grid gap-2 border-t border-border/60 pt-4">
        {check.data && notListed > 0 && (
          <p className="text-sm break-words">
            {notListed.toLocaleString()} {notListed === 1 ? 'title is' : 'titles are'} not in this list: undone since, or new. Make the list again to see{' '}
            {notListed === 1 ? 'it' : 'them'}.
          </p>
        )}
        {held > 0 && (
          <p className="text-sm break-words">
            {held === titles ? (held === 1 ? 'This title was' : 'These titles were') : `${held.toLocaleString()} of them ${held === 1 ? 'was' : 'were'}`} held
            back with this list. Make the list again: it shows what is there now.
          </p>
        )}
        {deleted > 0 && (
          <p className="text-sm font-medium break-words text-destructive">
            {deleted.toLocaleString()} {deleted === 1 ? 'file is' : 'files are'} deleted because of it ({formatBytes(deletedBytes)}), as you chose in the list.{' '}
            {deletedWhen}
          </p>
        )}
        <div className="flex flex-wrap items-center gap-3">
          <Button disabled={blocked || press.isPending || !check.data || titles === 0} onClick={() => press.mutate(undefined)}>
            {press.isPending || check.isPending ? <Loader2Icon className="animate-spin" /> : <PlayIcon />}{' '}
            {goButton({ titles: check.data?.ahead.titles, failed: check.isError })}
          </Button>
          <span className="min-w-0 flex-1 basis-52 text-xs text-muted-foreground">
            It does what the list says, and nothing else. You can pause it, stop it, and undo the moves and names afterwards.
          </span>
        </div>
      </div>
    </>
  )
}

/** Go for one title, in the list, as long as the list holds for it. */
export function TryTitle({ list, title }: { list: number; title: ListTitle }) {
  const { page, atWork } = useGo()
  const [refused, setRefused] = useState<AppInTheWay[]>([])
  const [off, setOff] = useState<number[]>([])
  const [ids] = useState(() => pressing())
  const press = usePress(async () => {
    const pressed = await api.pressTakeoverGo(list, { titleId: title.titleId }, off, ids.idFor([list, title.titleId, off]))
    ids.answered()
    setRefused(pressed.outcome === 'refused' ? pressed.apps : [])
    if (pressed.outcome === 'begun') toast.success(`${title.title} is taken over. See below the list.`)
  })
  const open = atWork || page.data?.goes.some((go) => go.state === 'paused')
  const cannot = cannotGoText(title)
  if (cannot) return <p className="border-l border-border/60 pb-3 pl-3 text-sm text-muted-foreground">{cannot}</p>
  return (
    <div className="grid gap-2 border-l border-border/60 pb-3 pl-3">
      {refused.length > 0 && <Apps apps={refused} off={off} onOff={setOff} />}
      <div>
        <Button size="sm" variant="outline" disabled={press.isPending || open} onClick={() => press.mutate(undefined)}>
          {press.isPending ? <Loader2Icon className="animate-spin" /> : <PlayIcon />} Go for this title only
        </Button>
      </div>
    </div>
  )
}

/** The titles of a Go with what became of each, a hundred at a time. */
function GoTitles({ go }: { go: TakeoverGo }) {
  const first = (go.titles.held ?? 0) > 0 ? 'held' : null
  const [state, setState] = useState<GoTitleState | null>(first)
  const titles = useInfiniteQuery({
    queryKey: ['takeover-go-titles', go.id, state, JSON.stringify(go.titles)],
    queryFn: ({ pageParam }) => api.takeoverGoTitles(go.id, state, pageParam),
    initialPageParam: 0,
    getNextPageParam: (last) => last.next ?? undefined,
    placeholderData: (before) => before,
  })
  const undo = usePress((titleId: number) => api.undoTakeoverGo(go.id, titleId))
  const all = titles.data?.pages.flatMap((page) => page.titles) ?? []
  const states = TITLE_STATES.filter((one) => go.titles[one.state])
  return (
    <div>
      <div className="flex flex-wrap gap-2">
        <Button size="sm" variant={state === null ? 'secondary' : 'outline'} aria-pressed={state === null} onClick={() => setState(null)}>
          All
        </Button>
        {states.map((one) => (
          <Button
            key={one.state}
            size="sm"
            variant={state === one.state ? 'secondary' : 'outline'}
            aria-pressed={state === one.state}
            onClick={() => setState(one.state)}
          >
            {one.name} <span className="text-muted-foreground">{go.titles[one.state]?.toLocaleString()}</span>
          </Button>
        ))}
      </div>
      {titles.isPending && <Skeleton className="mt-3 h-16 w-full" />}
      {titles.isError && <p className="mt-3 text-sm text-destructive">{titles.error.message}</p>}
      <ul className="mt-2 max-h-96 divide-y divide-border/60 overflow-y-auto">
        {all.map((title) => (
          <li key={title.id} className="flex items-start justify-between gap-3 py-2 text-sm">
            <div className="min-w-0">
              <p className="break-words">{title.title}</p>
              <p className="text-xs break-words text-muted-foreground">
                {stateName(title.state)}
                {title.why && `. ${title.why}`}
              </p>
            </div>
            {title.canUndo && (
              <Button
                variant="ghost"
                size="sm"
                className="shrink-0"
                aria-label={`Undo ${title.title}`}
                disabled={undo.isPending}
                onClick={() => undo.mutate(title.titleId)}
              >
                <Undo2Icon /> Undo
              </Button>
            )}
          </li>
        ))}
      </ul>
      {titles.hasNextPage && (
        <Button variant="outline" size="sm" className="mt-2" disabled={titles.isFetchingNextPage} onClick={() => void titles.fetchNextPage()}>
          {titles.isFetchingNextPage && <Loader2Icon className="animate-spin" />} Show more titles
        </Button>
      )}
    </div>
  )
}

/** One Go: how far it is, its buttons, and its titles. */
function GoRow({ go, newest }: { go: TakeoverGo; newest: boolean }) {
  const [open, setOpen] = useState(newest)
  const [sure, setSure] = useState(false)
  const [refused, setRefused] = useState<AppInTheWay[]>([])
  const [off, setOff] = useState<number[]>([])
  const pause = usePress(() => api.pauseTakeoverGo(go.id))
  const stop = usePress(() => api.stopTakeoverGo(go.id))
  const [ids] = useState(() => pressing())
  const resume = usePress(async () => {
    const pressed = await api.resumeTakeoverGo(go.id, off, ids.idFor([go.id, off]))
    ids.answered()
    setRefused(pressed.outcome === 'refused' ? pressed.apps : [])
  })
  const undo = usePress(() => api.undoTakeoverGo(go.id))
  const { percent } = progress(go)
  const on = go.state === 'going' || go.state === 'paused'
  const busy = pause.isPending || stop.isPending || resume.isPending || undo.isPending
  const overTitles = (go.titles.done ?? 0) + (go.titles.free ?? 0)
  // It goes on by itself as soon as the app answers; or somebody says that it is off.
  const waitsForApp = go.waitsForApps.length > 0
  return (
    <li className="grid min-w-0 gap-3 rounded-lg border border-border/60 px-3 py-3">
      <div className="flex flex-wrap items-baseline justify-between gap-x-3 gap-y-1">
        <p className="min-w-0 text-sm font-medium break-words">{go.onlyFor ?? 'Everything'}</p>
        <span className="text-xs text-muted-foreground">{when(go.createdAt)}</span>
      </div>
      {on && (
        <div
          role="progressbar"
          aria-label="How far the takeover is"
          aria-valuenow={percent}
          aria-valuemin={0}
          aria-valuemax={100}
          className="h-2 overflow-hidden rounded-full bg-muted"
        >
          <div className={`h-full transition-[width] ${go.state === 'paused' ? 'bg-amber-500' : 'bg-primary'}`} style={{ width: `${percent}%` }} />
        </div>
      )}
      <p role={on ? 'status' : undefined} className="text-sm break-words text-muted-foreground">
        {goText(go)} {go.renamed > 0 && `${go.renamed.toLocaleString()} ${go.renamed === 1 ? 'file has' : 'files have'} another name.`}
      </p>
      {refused.length > 0 && <Apps apps={refused} off={off} onOff={setOff} />}
      <div className="flex flex-wrap items-center gap-2">
        {go.state === 'going' && !waitsForApp && (
          <Button size="sm" variant="outline" disabled={busy} onClick={() => pause.mutate(undefined)}>
            <PauseIcon /> Pause
          </Button>
        )}
        {waitsForApp && (
          <Button size="sm" variant="outline" disabled={busy} onClick={() => pause.mutate(undefined)}>
            <PauseIcon /> Pause, to say that it is off
          </Button>
        )}
        {go.state === 'paused' && (
          <Button size="sm" disabled={busy} onClick={() => resume.mutate(undefined)}>
            {resume.isPending ? <Loader2Icon className="animate-spin" /> : <PlayIcon />} Go on
          </Button>
        )}
        {on && (
          <Button size="sm" variant="outline" disabled={busy} onClick={() => stop.mutate(undefined)}>
            <SquareIcon /> Stop
          </Button>
        )}
        {!on && overTitles > 0 && !sure && (
          <Button size="sm" variant="outline" disabled={busy || isAtWork(go)} onClick={() => setSure(true)}>
            <Undo2Icon /> Undo all of it
          </Button>
        )}
        <Button size="sm" variant="ghost" aria-expanded={open} onClick={() => setOpen(!open)}>
          {open ? 'Hide the titles' : 'Show the titles'}
        </Button>
      </div>
      {sure && !on && (
        <div className="grid gap-2 rounded-lg border border-primary/60 bg-primary/5 px-3 py-2 text-sm">
          <p className="break-words">
            {overTitles.toLocaleString()} {overTitles === 1 ? 'title gets its old names and folders' : 'titles get their old names and folders'} back and{' '}
            {overTitles === 1 ? 'is' : 'are'} left alone again. What was fetched since stays. What was replaced by a better file is not undone by this.
          </p>
          <div className="flex flex-wrap gap-2">
            <Button
              size="sm"
              disabled={busy}
              onClick={() => {
                setSure(false)
                undo.mutate(undefined)
              }}
            >
              <Undo2Icon /> Undo it
            </Button>
            <Button size="sm" variant="ghost" onClick={() => setSure(false)}>
              Keep it
            </Button>
          </div>
        </div>
      )}
      {open && <GoTitles key={`${go.id}-${(go.titles.held ?? 0) > 0}`} go={go} />}
    </li>
  )
}

/** Moving over, part 3: carries out the list after one yes (docs/takeover.md). */
export function TakeoverGoCard() {
  const { page } = useGo()
  const lists = useQuery({ queryKey: ['takeover-list'], queryFn: api.takeoverList })
  const { goes, waiting } = page.data ?? { goes: [], waiting: [] }
  const list = lists.data?.list
  const open = goes.find((go) => go.state === 'going' || go.state === 'paused' || isAtWork(go))
  const ready = list?.summary && !list.summary.onlyLooking && waiting.length > 0 ? list : null
  const making = lists.data?.newest?.state === 'making'
  if (page.data && goes.length === 0 && waiting.length === 0) return null
  return (
    <Card>
      <CardHeader>
        <CardTitle>Take over</CardTitle>
        <CardDescription>
          Carries out the list, one title after the other. Each is compared with the list first, and held back when anything is different. Nothing is written
          over, and nothing is deleted that you did not choose. After that AlphaReign looks after the title as after every other.
        </CardDescription>
      </CardHeader>
      <CardContent className="grid gap-5">
        {page.isPending && <Skeleton className="h-16 w-full" />}
        {page.isError && <p className="text-sm text-destructive">Could not load the takeover: {page.error.message}</p>}
        {page.data && !open && waiting.length > 0 && !ready && (
          <p className="text-sm text-muted-foreground">{making ? 'The list is being made.' : 'Make the list above first, and look at it.'}</p>
        )}
        {!open && ready && !making && <Press key={ready.id} list={ready} waiting={waiting} goes={goes} />}
        {goes.length > 0 && (
          <section aria-labelledby="go-goes" className={open || !ready ? '' : 'border-t border-border/60 pt-4'}>
            <h3 id="go-goes" className="text-sm font-medium">
              {open ? 'Going on now' : 'What was done'}
            </h3>
            <ul className="mt-2 grid gap-3">
              {goes.map((go, index) => (
                <GoRow key={go.id} go={go} newest={index === 0} />
              ))}
            </ul>
          </section>
        )}
      </CardContent>
    </Card>
  )
}
