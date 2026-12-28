import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { ArrowDownToLineIcon, CheckIcon, ChevronDownIcon, CopyIcon, FolderInputIcon, FolderPlusIcon, Loader2Icon, RefreshCwIcon, TriangleAlertIcon, XIcon } from 'lucide-react'
import { useMemo, useState } from 'react'
import { toast } from 'sonner'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { importFilesApi, type ImportFile, type ImportOutcome, type Item, type MediaFile, type TitleFolders } from '@/lib/api'
import { copyText } from '@/lib/copy-text'
import { formatBytes } from '@/lib/format'
import { selectClass } from '@/lib/styles'

/** What a person chose for one file: the items, as "12" or "12,13", or "" to skip it; and whether to replace. */
interface Choice {
  items: string
  replace: boolean
}

const HOW: Record<ImportFile['how'], { label: string; help: string }> = {
  name: { label: 'Sure', help: 'The name says the season and episode.' },
  number: { label: 'Likely', help: 'The name gives the number from the first episode, or the season by the series’ name.' },
  folder: { label: 'Likely', help: 'A number in the name, and the season from the folder.' },
  order: { label: 'Guess', help: 'The name says nothing: this is the next episode without a file, in the order of the names.' },
  none: { label: 'No guess', help: 'Choose the episode, or skip the file.' },
}

function episodeLabel(item: Item): string {
  if (item.kind !== 'episode') return 'The movie'
  const code = `S${String(item.seasonNumber ?? 0).padStart(2, '0')}E${String(item.episodeNumber ?? 0).padStart(2, '0')}`
  return item.name ? `${code} · ${item.name}` : code
}

function codeOf(item: Item): string {
  return item.kind === 'episode' ? `S${String(item.seasonNumber ?? 0).padStart(2, '0')}E${String(item.episodeNumber ?? 0).padStart(2, '0')}` : 'The movie'
}

/**
 * Files copied into the title's folder by hand, or sent from here: each with AlphaReign's guess of
 * its episode, to set or change, then imported, named and moved in one go. Closed at first.
 */
export function ImportFiles({ titleId, items, files }: { titleId: number; items: Item[]; files: MediaFile[] }) {
  const [open, setOpen] = useState(false)
  return (
    <Card className="mt-10 bg-card/60 backdrop-blur">
      <CardHeader>
        <CardTitle>
          <button
            type="button"
            aria-expanded={open}
            className="flex w-full items-center justify-between gap-3 rounded-md text-left outline-none focus-visible:ring-2 focus-visible:ring-ring"
            onClick={() => setOpen(!open)}
          >
            <span className="flex items-center gap-2">
              <FolderInputIcon className="size-5" aria-hidden /> Import files
            </span>
            <ChevronDownIcon className={`size-4 text-muted-foreground transition-transform ${open ? 'rotate-180' : ''}`} />
          </button>
        </CardTitle>
        {!open && (
          <CardDescription>Files you copied into this title’s folder yourself: choose their episodes, and AlphaReign names and moves them.</CardDescription>
        )}
      </CardHeader>
      {open && (
        <CardContent>
          <ImportPanel titleId={titleId} items={items} files={files} />
        </CardContent>
      )}
    </Card>
  )
}

/** The title's folders that are there, each with its path from the media folder down, to copy. */
function FolderList({ folders }: { folders: TitleFolders }) {
  const copy = (path: string) =>
    void copyText(path).then((done) => (done ? toast.success('Copied') : toast.error('Could not copy. Select the path and copy it.')))
  return (
    <ul className="grid max-h-72 gap-1 overflow-y-auto rounded-lg border border-border/60 p-2" aria-label="Folders of this title">
      {folders.folders.map((folder) => (
        <li key={folder.path} className="flex items-center gap-2">
          <span className="min-w-0 flex-1 px-1.5">
            <code className="wrap-anywhere select-all">{folder.path}</code>
            {folder.season === 0 && <span className="text-xs text-muted-foreground"> (specials)</span>}
          </span>
          <Button variant="ghost" size="sm" aria-label={`Copy ${folder.path}`} onClick={() => copy(folder.path)}>
            <CopyIcon /> Copy
          </Button>
        </li>
      ))}
    </ul>
  )
}

function ImportPanel({ titleId, items, files }: { titleId: number; items: Item[]; files: MediaFile[] }) {
  const queryClient = useQueryClient()
  const scan = useQuery({ queryKey: ['import-files', titleId], queryFn: () => importFilesApi.scan(titleId) })
  const [choices, setChoices] = useState<Record<string, Choice>>({})
  const [stopDownloads, setStopDownloads] = useState(false)
  const [outcomes, setOutcomes] = useState<ImportOutcome[]>([])

  const episodes = useMemo(
    () =>
      items
        .filter((item) => item.kind === 'episode' || item.kind === 'movie')
        .toSorted((a, b) => {
          // Specials last, as on the page.
          const season = (item: Item) => (item.seasonNumber === 0 ? 9999 : (item.seasonNumber ?? 0))
          return season(a) - season(b) || (a.episodeNumber ?? 0) - (b.episodeNumber ?? 0)
        }),
    [items],
  )
  const byId = useMemo(() => new Map(episodes.map((item) => [item.id, item])), [episodes])
  const fileOf = useMemo(() => {
    const map = new Map<number, MediaFile>()
    for (const file of files) if (file.deletedAt === null) map.set(file.itemId, file)
    return map
  }, [files])

  const list = scan.data?.scan.files ?? []
  // A file's choice: what the person set, else the guess. An unreadable file is skipped.
  const choiceOf = (file: ImportFile): Choice => choices[file.path] ?? { items: file.unreadable ? '' : file.guess.join(','), replace: false }
  const set = (path: string, change: Partial<Choice>) =>
    setChoices((all) => {
      const file = list.find((f) => f.path === path)
      const current = all[path] ?? (file ? choiceOf(file) : { items: '', replace: false })
      return { ...all, [path]: { ...current, ...change } }
    })
  const idsOf = (choice: Choice) => (choice.items ? choice.items.split(',').map(Number) : [])

  // Which files go for which item: two files for one item is a conflict.
  const claims = new Map<number, number>()
  for (const file of list) for (const id of idsOf(choiceOf(file))) claims.set(id, (claims.get(id) ?? 0) + 1)
  const chosen = list.filter((file) => choiceOf(file).items !== '' && !file.unreadable)
  const downloading = new Set(chosen.flatMap((file) => idsOf(choiceOf(file))).filter((id) => byId.get(id)?.state === 'downloading'))
  const doubled = chosen.some((file) => idsOf(choiceOf(file)).some((id) => (claims.get(id) ?? 0) > 1))

  /** From this file down, the next episodes in order, one each. */
  const fillDown = (index: number) => {
    const start = idsOf(choiceOf(list[index]))
    const from = start.length > 0 ? episodes.findIndex((item) => item.id === start[start.length - 1]) : -1
    if (from < 0) return toast.error('Choose this file’s episode first.')
    setChoices((all) => {
      const next = { ...all }
      list.slice(index + 1).forEach((file, offset) => {
        const item = episodes[from + 1 + offset]
        next[file.path] = { items: item && !file.unreadable ? String(item.id) : '', replace: false }
      })
      return next
    })
  }

  const run = useMutation({
    mutationFn: () =>
      importFilesApi.run(
        titleId,
        chosen.map((file) => ({ path: file.path, itemIds: idsOf(choiceOf(file)), replace: choiceOf(file).replace })),
        stopDownloads,
      ),
    onSuccess: ({ outcomes }) => {
      setOutcomes(outcomes)
      setChoices({})
      const done = outcomes.filter((o) => o.imported).length
      const failed = outcomes.length - done
      if (failed === 0) toast.success(`Imported ${done} ${done === 1 ? 'file' : 'files'}.`)
      else toast.warning(`Imported ${done} of ${outcomes.length}. The others say why below.`)
      for (const queryKey of [['title'], ['titles'], ['import-files', titleId], ['history']]) void queryClient.invalidateQueries({ queryKey })
    },
    onError: (error) => toast.error(error.message),
  })

  const makeFolders = useMutation({
    mutationFn: () => importFilesApi.makeFolders(titleId),
    onSuccess: ({ made }) => {
      toast.success(made === 1 ? 'Created the folder.' : `Created ${made} folders.`)
      void queryClient.invalidateQueries({ queryKey: ['import-files', titleId] })
    },
    onError: (error) => toast.error(error.message),
  })

  if (scan.isPending) return <p className="text-sm text-muted-foreground">Looking through the folder…</p>
  if (scan.isError) return <p className="text-sm text-destructive">The folder could not be read: {scan.error.message}</p>
  const { folder, folders, titleFolders } = scan.data.scan
  const seasons = titleFolders.folders.length > 1

  return (
    <div className="grid gap-4 text-sm">
      <div className="grid gap-1">
        {titleFolders.complete ? (
          <>
            <p>
              {seasons ? 'The folders are there.' : 'The folder is there.'} Open {seasons ? 'one' : 'it'} in Finder or Explorer, on the network share that holds
              your library, and drop video files in, under any name. Subtitle files with the same name go along. They appear here after “Look again”.
            </p>
            <FolderList folders={titleFolders} />
          </>
        ) : (
          <>
            <p>
              Copy video files into <code className="rounded bg-muted px-1.5 py-0.5 break-all">{folder}</code>, in any folder inside it and under any name.
              Subtitle files with the same name go along. Then look again.
            </p>
            <p className="text-muted-foreground">
              “{seasons ? 'Create folders' : 'Create folder'}” makes {seasons ? 'the folder of this series and one for each season' : 'the folder of this title'},
              named as AlphaReign names {seasons ? 'them' : 'it'}, so that you only have to drop the files in.
            </p>
          </>
        )}
        {folders.length > 1 && <p className="text-muted-foreground">Also looked through: {folders.slice(1).join(', ')}</p>}
        <div className="mt-2 flex flex-wrap items-center gap-2">
          {!titleFolders.complete && (
            <Button size="sm" disabled={makeFolders.isPending || scan.isFetching} onClick={() => makeFolders.mutate()}>
              {makeFolders.isPending ? <Loader2Icon className="animate-spin" /> : <FolderPlusIcon />} {seasons ? 'Create folders' : 'Create folder'}
            </Button>
          )}
          <Button variant="outline" size="sm" disabled={scan.isFetching} onClick={() => void scan.refetch()}>
            {scan.isFetching ? <Loader2Icon className="animate-spin" /> : <RefreshCwIcon />} Look again
          </Button>
        </div>
      </div>

      {outcomes.length > 0 && (
        <ul className="grid gap-1 rounded-lg border border-border/60 p-3" aria-label="How the import went">
          {outcomes.map((outcome) => (
            <li key={outcome.path} className="flex items-start gap-2">
              {outcome.imported ? (
                <CheckIcon className="mt-0.5 size-4 shrink-0 text-primary" aria-hidden />
              ) : (
                <XIcon className="mt-0.5 size-4 shrink-0 text-destructive" aria-hidden />
              )}
              <span className="min-w-0 break-all">
                <span className="text-muted-foreground">{outcome.path.split('/').pop()}:</span> {outcome.message}
              </span>
            </li>
          ))}
        </ul>
      )}

      {list.length === 0 ? (
        <p className="text-muted-foreground">No new video files here. Files AlphaReign knows already are not listed.</p>
      ) : (
        <>
          <ul className="divide-y divide-border/60">
            {list.map((file, index) => {
              const choice = choiceOf(file)
              const ids = idsOf(choice)
              const existing = ids.map((id) => fileOf.get(id)).filter((f): f is MediaFile => f !== undefined)
              const twice = ids.some((id) => (claims.get(id) ?? 0) > 1)
              const multi = file.guess.length > 1
              return (
                <li key={file.path} className="grid gap-2 py-3">
                  <div className="flex flex-wrap items-baseline gap-x-3 gap-y-1">
                    <span className="min-w-0 flex-1 font-medium break-all">{file.name}</span>
                    <span className="text-xs text-muted-foreground tabular-nums">
                      {formatBytes(file.sizeBytes)}
                      {file.quality && ` · ${file.quality}`}
                      {file.subtitles > 0 && ` · ${file.subtitles} ${file.subtitles === 1 ? 'subtitle' : 'subtitles'}`}
                    </span>
                    {!file.unreadable && (
                      <span className="rounded-full bg-muted px-2 py-0.5 text-xs" title={HOW[file.how].help}>
                        {HOW[file.how].label}
                      </span>
                    )}
                  </div>
                  {file.unreadable ? (
                    <p className="text-xs text-destructive">It cannot be read as a video ({file.unreadable}), so it cannot be imported.</p>
                  ) : (
                    <div className="flex flex-wrap items-center gap-2">
                      <select
                        aria-label={`Episode for ${file.name}`}
                        className={`${selectClass} max-w-full min-w-0 flex-1 sm:max-w-md`}
                        value={choice.items}
                        onChange={(event) => set(file.path, { items: event.target.value, replace: false })}
                      >
                        <option value="">Skip this file</option>
                        {multi && (
                          <option value={file.guess.join(',')}>
                            {file.guess.map((id) => (byId.get(id) ? codeOf(byId.get(id) as Item) : id)).join(' + ')} (one file, several episodes)
                          </option>
                        )}
                        {episodes.map((item) => (
                          <option key={item.id} value={String(item.id)}>
                            {episodeLabel(item)}
                            {fileOf.has(item.id) ? ' (has a file)' : ''}
                          </option>
                        ))}
                      </select>
                      {episodes.length > 1 && (
                        <Button variant="ghost" size="sm" title="Give the files below the next episodes, one each" onClick={() => fillDown(index)}>
                          <ArrowDownToLineIcon /> Fill down from here
                        </Button>
                      )}
                    </div>
                  )}
                  {file.note && <p className="text-xs text-muted-foreground">{file.note}</p>}
                  {twice && (
                    <p className="flex items-center gap-1 text-xs text-destructive">
                      <TriangleAlertIcon className="size-3.5" aria-hidden /> Another file here is for the same episode. Choose one of them.
                    </p>
                  )}
                  {existing.length > 0 && (
                    <label className="flex flex-wrap items-center gap-2 text-xs">
                      <input type="checkbox" checked={choice.replace} onChange={(event) => set(file.path, { replace: event.target.checked })} />
                      <span>
                        Replace the file it has now ({existing.map((f) => f.quality ?? 'quality not known').join(', ')}, {formatBytes(existing[0].sizeBytes)})
                        with this one ({file.quality ?? 'quality not known'}). Unticked, the file it has stays and this one is left.
                      </span>
                    </label>
                  )}
                </li>
              )
            })}
          </ul>
          {downloading.size > 0 && (
            <label className="flex items-start gap-2 rounded-lg border border-amber-500/40 bg-amber-500/10 p-3">
              <input type="checkbox" className="mt-0.5" checked={stopDownloads} onChange={(event) => setStopDownloads(event.target.checked)} />
              <span>
                {downloading.size === 1 ? 'One of these episodes has a download' : `${downloading.size} of these episodes have downloads`} on its way. Stop{' '}
                {downloading.size === 1 ? 'it' : 'them'} and use these files instead. A season pack stops for all of its episodes; the others are searched for
                again. Unticked, those files are left.
              </span>
            </label>
          )}
          <div className="flex flex-wrap items-center gap-3">
            <Button disabled={chosen.length === 0 || doubled || run.isPending} onClick={() => run.mutate()}>
              {run.isPending ? <Loader2Icon className="animate-spin" /> : <CheckIcon />} Finish: import {chosen.length} {chosen.length === 1 ? 'file' : 'files'}
            </Button>
            <span className="text-xs text-muted-foreground">
              Each file is named as the library names files and moved into its season folder. The old file is kept for 30 days in .alphareign-replaced.
            </span>
          </div>
        </>
      )}
    </div>
  )
}
