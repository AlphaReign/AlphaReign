import { useInfiniteQuery, useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { ArrowRightIcon, ChevronDownIcon, ChevronRightIcon, ListChecksIcon, Loader2Icon, SquareIcon, TriangleAlertIcon } from 'lucide-react'
import { useState } from 'react'
import { toast } from 'sonner'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { Skeleton } from '@/components/ui/skeleton'
import { api, type ListSummary, type ListTitle, type ListWhat, type OldFolder, type RuleSide, type TakeoverList, type TakeoverRule } from '@/lib/api'
import { formatBytes } from '@/lib/format'
import { selectClass } from '@/lib/styles'
import { TryTitle } from '@/components/takeover-go-card'
import {
  WHATS,
  changedFolders,
  changedRules,
  choicesToSend,
  copiesText,
  deletesText,
  howText,
  inShort,
  nameOf,
  roomText,
  searchText,
} from '@/lib/takeover-list'

const when = (seconds: number) => new Date(seconds * 1000).toLocaleString(undefined, { dateStyle: 'medium', timeStyle: 'short' })

/** In plain words, before anything else: what becomes of the files. */
function InShort({ summary }: { summary: ListSummary }) {
  const search = searchText(summary.search)
  return (
    <section aria-labelledby="list-short">
      <h3 id="list-short" className="text-sm font-medium">
        In short
      </h3>
      <p className="mt-1 text-sm text-muted-foreground">
        {summary.files.files.toLocaleString()} files of {summary.titles.toLocaleString()} titles, {formatBytes(summary.files.bytes)}. A file can be in more than
        one line: moved, and looked for in better quality.
      </p>
      <ul className="mt-3 grid gap-2">
        {inShort(summary).map(({ what, text, means, sum }) => (
          <li
            key={what}
            className={`rounded-lg border px-3 py-2 text-sm ${what === 'deleted' && sum.files > 0 ? 'border-destructive/60 bg-destructive/5' : 'border-border/60'}`}
          >
            <div className="flex items-baseline justify-between gap-3">
              <span className="min-w-0 font-medium">{text}</span>
              {sum.bytes > 0 && <span className="shrink-0 text-xs text-muted-foreground">{formatBytes(sum.bytes)}</span>}
            </div>
            {means && <p className="text-xs text-muted-foreground">{means}</p>}
          </li>
        ))}
      </ul>
      <dl className="mt-3 grid gap-2 text-sm">
        <div>
          <dt className="font-medium">Room on the disk</dt>
          <dd className="text-muted-foreground">{roomText(summary)}</dd>
          {summary.copies.map((copies) => (
            <dd key={copies.libraries.join()} className={copies.fits ? 'text-muted-foreground' : 'text-destructive'}>
              {copiesText(copies)}
            </dd>
          ))}
        </div>
        {search && (
          <div>
            <dt className="font-medium">How long the search takes</dt>
            <dd className="text-muted-foreground">{search}</dd>
          </div>
        )}
      </dl>
    </section>
  )
}

const VERDICT: Record<TakeoverRule['verdict'], string> = { same: 'The same', differs: 'Differs', absent: 'Only on one side' }

/** One rule: theirs and ours side by side, and which one holds. */
function RuleRow({ rule, picked, disabled, onPick }: { rule: TakeoverRule; picked: RuleSide | null; disabled: boolean; onPick: (side: RuleSide) => void }) {
  const sides = [
    { side: 'theirs', name: 'Theirs', text: rule.theirs },
    { side: 'ours', name: 'Ours', text: rule.ours },
  ] as const
  return (
    <fieldset className="min-w-0 py-4" disabled={disabled}>
      <legend className="sr-only">
        {rule.about}: {rule.name}
      </legend>
      <div className="flex flex-wrap items-baseline justify-between gap-x-3 gap-y-1">
        <p className="min-w-0 text-sm break-words">
          <span className="font-medium">{rule.about}</span> <span className="text-muted-foreground">{rule.name}</span>
        </p>
        <span className="text-xs text-muted-foreground">
          {rule.titles > 0 && `${rule.titles.toLocaleString()} ${rule.titles === 1 ? 'title' : 'titles'} · `}
          {VERDICT[rule.verdict]}
        </span>
      </div>
      <div className="mt-2 grid gap-2 sm:grid-cols-2">
        {sides.map(({ side, name, text }) => {
          const body = (
            <span className="min-w-0">
              <span className="block text-xs font-medium">{name}</span>
              <span className="block text-xs break-words text-muted-foreground">{text ?? (side === 'ours' ? 'Not in AlphaReign' : 'Not there')}</span>
            </span>
          )
          const look = `flex items-start gap-2 rounded-lg border px-3 py-2 ${picked === side ? 'border-primary bg-primary/5' : 'border-border/60'}`
          return rule.chosen === null ? (
            <div key={side} className={look}>
              {body}
            </div>
          ) : (
            <label key={side} className={`${look} cursor-pointer`}>
              <input
                type="radio"
                name={`rule-${rule.key}`}
                className="mt-0.5 size-4 shrink-0 accent-primary"
                checked={picked === side}
                onChange={() => onPick(side)}
              />
              {body}
            </label>
          )
        })}
      </div>
      {(rule.notes.length > 0 || rule.deletes) && (
        <ul className="mt-2 grid list-disc gap-1 pl-4 text-xs break-words text-muted-foreground">
          {rule.deletes && <li className={rule.deletes[0] > 0 ? 'text-destructive' : ''}>{deletesText(rule.deletes)}</li>}
          {rule.notes.map((note) => (
            <li key={note}>{note}</li>
          ))}
        </ul>
      )}
    </fieldset>
  )
}

/** One choice for each old folder: a library of its own, or one that is here. */
function Folders({
  folders,
  picked,
  disabled,
  onPick,
}: {
  folders: OldFolder[]
  picked: Record<string, number | null>
  disabled: boolean
  onPick: (folder: number, into: number | null) => void
}) {
  return (
    <section aria-labelledby="list-folders" className="border-t border-border/60 pt-4">
      <h3 id="list-folders" className="text-sm font-medium">
        The old folders
      </h3>
      <p className="mt-1 text-sm text-muted-foreground">
        The files of each can go into a library you have, and get its rules, or stay in a library of their own. Undo brings them back.
      </p>
      <ul className="divide-y divide-border/60">
        {folders.map((folder) => {
          const into = picked[folder.libraryId] === undefined ? folder.into : picked[folder.libraryId]
          return (
            <li key={folder.libraryId} className="grid gap-2 py-4">
              <div className="flex flex-wrap items-center justify-between gap-3">
                <div className="min-w-0">
                  <label htmlFor={`folder-${folder.libraryId}`} className="text-sm font-medium break-all">
                    {folder.folder}
                  </label>
                  <p className="text-xs text-muted-foreground">
                    {folder.titles.toLocaleString()} {folder.titles === 1 ? 'title' : 'titles'}, {formatBytes(folder.files.bytes)}
                  </p>
                </div>
                <select
                  id={`folder-${folder.libraryId}`}
                  className={`${selectClass} max-w-full min-w-0`}
                  disabled={disabled}
                  value={into ?? ''}
                  onChange={(event) => onPick(folder.libraryId, event.target.value === '' ? null : Number(event.target.value))}
                >
                  <option value="">Stays a library of its own</option>
                  {folder.choices.map((library) => (
                    <option key={library.id} value={library.id}>
                      Goes into {library.name}
                      {library.id === folder.suggested ? ' (suggested)' : ''}
                    </option>
                  ))}
                </select>
              </div>
              {into === folder.into && (
                <p className={`text-xs break-words ${folder.how === 'refused' ? 'text-destructive' : 'text-muted-foreground'}`}>{howText(folder)}</p>
              )}
            </li>
          )
        })}
      </ul>
    </section>
  )
}

/** The files of one title, each with what becomes of it and the rule that causes it. */
function Files({ list, title, what }: { list: number; title: number; what: ListWhat | null }) {
  const files = useQuery({ queryKey: ['takeover-list-files', list, title, what], queryFn: () => api.takeoverListFiles(list, title, what) })
  if (files.isPending) return <Skeleton className="my-2 h-10 w-full" />
  if (files.isError) return <p className="py-2 text-sm text-destructive">{files.error.message}</p>
  return (
    <ul className="grid gap-3 border-l border-border/60 py-2 pl-3 text-xs">
      {files.data.files.map((file) => (
        <li key={file.id} className="min-w-0">
          <div className="flex flex-wrap items-baseline gap-x-2 gap-y-1">
            <span className="min-w-0 font-medium break-words">{file.label}</span>
            <Badge variant={file.what === 'deleted' ? 'destructive' : 'secondary'}>{nameOf(file.what)}</Badge>
            {file.bytes > 0 && <span className="text-muted-foreground">{formatBytes(file.bytes)}</span>}
          </div>
          <p className="break-words text-muted-foreground">{file.why}</p>
          {file.becomes ? (
            <p className="mt-1 font-mono text-[0.7rem] leading-snug break-all">
              <span className="text-muted-foreground">{file.path}</span> <ArrowRightIcon className="inline size-3" aria-label="becomes" /> {file.becomes}
            </p>
          ) : (
            file.path && <p className="mt-1 font-mono text-[0.7rem] leading-snug break-all text-muted-foreground">{file.path}</p>
          )}
        </li>
      ))}
    </ul>
  )
}

/** What lies beside the videos of a title: what goes along, and what stays. */
function Beside({ list, title }: { list: number; title: number }) {
  const beside = useQuery({ queryKey: ['takeover-list-beside', list, title], queryFn: () => api.takeoverListBeside(list, title) })
  if (!beside.data || beside.data.beside.length === 0) return null
  const along = beside.data.beside.filter((file) => file.becomes !== null)
  const stays = beside.data.beside.filter((file) => file.becomes === null)
  return (
    <div className="grid gap-2 border-l border-border/60 pb-2 pl-3 text-xs">
      <p className="font-medium">What lies beside them</p>
      {along.length > 0 && (
        <div>
          <p className="text-muted-foreground">Goes along:</p>
          <ul className="font-mono text-[0.7rem] leading-snug break-all">
            {along.map((file) => (
              <li key={file.path} className="mt-1">
                <span className="text-muted-foreground">{file.path}</span> <ArrowRightIcon className="inline size-3" aria-label="becomes" /> {file.becomes}
              </li>
            ))}
          </ul>
        </div>
      )}
      {stays.length > 0 && (
        <div>
          <p className="text-muted-foreground">Stays where it is:</p>
          <ul className="font-mono text-[0.7rem] leading-snug break-all text-muted-foreground">
            {stays.map((file) => (
              <li key={file.path} className="mt-1">
                {file.path}
              </li>
            ))}
          </ul>
        </div>
      )}
    </div>
  )
}

function TitleRow({ list, title, what, canGo }: { list: number; title: ListTitle; what: ListWhat | null; canGo: boolean }) {
  const [open, setOpen] = useState(false)
  const words = WHATS.filter((one) => title.counts[one.what]).map((one) => `${title.counts[one.what]?.files.toLocaleString()} ${one.name.toLowerCase()}`)
  return (
    <li>
      <button
        type="button"
        className="flex w-full items-start gap-2 rounded-md py-2 text-left text-sm hover:bg-accent/40"
        aria-expanded={open}
        onClick={() => setOpen(!open)}
      >
        {open ? <ChevronDownIcon className="mt-0.5 size-4 shrink-0" /> : <ChevronRightIcon className="mt-0.5 size-4 shrink-0" />}
        <span className="min-w-0">
          <span className="block font-medium break-words">{title.title}</span>
          <span className="block text-xs text-muted-foreground">
            {title.into && `Into ${title.into}: `}
            {words.join(', ')}
          </span>
        </span>
      </button>
      {open && (
        <>
          <Files list={list} title={title.titleId} what={what} />
          <Beside list={list} title={title.titleId} />
          {canGo && <TryTitle list={list} title={title} />}
        </>
      )}
    </li>
  )
}

/** Every title with its files, by library, a hundred at a time. */
function Titles({ list, summary }: { list: number; summary: ListSummary }) {
  const [what, setWhat] = useState<ListWhat | null>(null)
  const titles = useInfiniteQuery({
    queryKey: ['takeover-list-titles', list, what],
    queryFn: ({ pageParam }) => api.takeoverListTitles(list, what, pageParam),
    initialPageParam: 0,
    getNextPageParam: (last) => last.next ?? undefined,
  })
  const all = titles.data?.pages.flatMap((page) => page.titles) ?? []
  return (
    <section aria-labelledby="list-files" className="border-t border-border/60 pt-4">
      <h3 id="list-files" className="text-sm font-medium">
        File by file
      </h3>
      <div className="mt-2 flex flex-wrap gap-2">
        <Button size="sm" variant={what === null ? 'secondary' : 'outline'} aria-pressed={what === null} onClick={() => setWhat(null)}>
          All
        </Button>
        {WHATS.filter((one) => summary.counts[one.what]).map((one) => (
          <Button
            key={one.what}
            size="sm"
            variant={what === one.what ? 'secondary' : 'outline'}
            aria-pressed={what === one.what}
            onClick={() => setWhat(one.what)}
          >
            {one.name} <span className="text-muted-foreground">{summary.counts[one.what]?.files.toLocaleString()}</span>
          </Button>
        ))}
      </div>
      {titles.isPending && <Skeleton className="mt-3 h-24 w-full" />}
      {titles.isError && <p className="mt-3 text-sm text-destructive">{titles.error.message}</p>}
      {titles.data && all.length === 0 && <p className="mt-3 text-sm text-muted-foreground">No files.</p>}
      <ul className="mt-3">
        {all.flatMap((title, index) => [
          title.library !== all[index - 1]?.library && (
            <li key={`library-${title.titleId}`} className="pt-3 pb-1 text-xs font-medium text-muted-foreground">
              {title.library}
            </li>
          ),
          <TitleRow key={title.titleId} list={list} title={title} what={what} canGo={!summary.onlyLooking} />,
        ])}
      </ul>
      {titles.hasNextPage && (
        <Button variant="outline" size="sm" className="mt-2" disabled={titles.isFetchingNextPage} onClick={() => void titles.fetchNextPage()}>
          {titles.isFetchingNextPage && <Loader2Icon className="animate-spin" />} Show more titles
        </Button>
      )}
    </section>
  )
}

/** A list that is ready. The page gives it a key, so that what was picked for one does not stay for the next. */
function Ready({
  list,
  summary,
  busy,
  onAgain,
}: {
  list: TakeoverList
  summary: ListSummary
  busy: boolean
  onAgain: (choices: Record<string, RuleSide>, into: Record<string, number | null>) => void
}) {
  const [picked, setPicked] = useState<Record<string, RuleSide>>({})
  const [into, setInto] = useState<Record<string, number | null>>({})
  const changed = changedRules(summary.rules, picked).length + changedFolders(summary.folders, into).length
  const both = summary.rules.filter((rule) => rule.theirs !== null)
  const alone = summary.rules.filter((rule) => rule.theirs === null)
  return (
    <>
      {summary.warnings.length > 0 && (
        <ul aria-label="To know before" className="grid gap-2">
          {summary.warnings.map((text) => (
            <li key={text} className="flex items-start gap-2 rounded-lg border border-amber-500/40 bg-amber-500/5 px-3 py-2 text-sm">
              <TriangleAlertIcon className="mt-0.5 size-4 shrink-0 text-amber-600 dark:text-amber-400" />
              <span className="min-w-0 break-words">{text}</span>
            </li>
          ))}
        </ul>
      )}
      <InShort summary={summary} />
      {summary.folders.length > 0 && (
        <Folders folders={summary.folders} picked={into} disabled={busy} onPick={(folder, library) => setInto({ ...into, [folder]: library })} />
      )}
      <section aria-labelledby="list-rules" className="border-t border-border/60 pt-4">
        <h3 id="list-rules" className="text-sm font-medium">
          {summary.onlyLooking ? 'The rules' : 'Their rules and ours'}
        </h3>
        {!summary.onlyLooking && (
          <p className="mt-1 text-sm text-muted-foreground">
            Theirs are the rules of the old apps, ours those AlphaReign has now. Where you can choose, theirs is taken over for these titles only; nothing else
            in AlphaReign changes. Nothing that deletes is chosen for you.
          </p>
        )}
        <div className="divide-y divide-border/60">
          {both.map((rule) => (
            <RuleRow
              key={rule.key}
              rule={rule}
              picked={picked[rule.key] ?? rule.chosen}
              disabled={busy}
              onPick={(side) => setPicked({ ...picked, [rule.key]: side })}
            />
          ))}
        </div>
        {changed > 0 && (
          <div role="status" className="flex flex-wrap items-center justify-between gap-3 rounded-lg border border-primary/60 bg-primary/5 px-3 py-2">
            <p className="min-w-0 text-sm">
              You changed {changed === 1 ? 'one choice' : `${changed.toLocaleString()} choices`}. The list still shows what was chosen before.
            </p>
            <Button size="sm" disabled={busy} onClick={() => onAgain(choicesToSend(list.choices, picked), { ...list.into, ...into })}>
              <ListChecksIcon /> Make the list with it
            </Button>
          </div>
        )}
        {alone.length > 0 && (
          <div className="mt-4">
            <h4 className="text-xs font-medium text-muted-foreground">{summary.onlyLooking ? 'What AlphaReign does' : 'What the old apps do not have'}</h4>
            <ul className="mt-2 grid gap-2 text-sm">
              {alone.map((rule) => (
                <li key={`${rule.key}-${rule.name}`} className="min-w-0 break-words">
                  <span className="font-medium">{rule.about}</span> <span className="text-muted-foreground">{rule.name}</span>
                  <p className="text-xs text-muted-foreground">{[rule.ours, ...rule.notes].filter(Boolean).join('. ').replaceAll('..', '.')}</p>
                </li>
              ))}
            </ul>
          </div>
        )}
      </section>
      <Titles list={list.id} summary={summary} />
    </>
  )
}

/** Moving over, part 2: what AlphaReign will do with the files, before anything happens (docs/takeover.md). */
export function TakeoverListCard() {
  const queryClient = useQueryClient()
  const page = useQuery({
    queryKey: ['takeover-list'],
    queryFn: api.takeoverList,
    refetchInterval: (query) => (query.state.data?.newest?.state === 'making' ? 1500 : false),
  })
  const options = {
    onSuccess: () => void queryClient.invalidateQueries({ queryKey: ['takeover-list'] }),
    onError: (error: Error) => toast.error(error.message),
  }
  const begin = useMutation({
    mutationFn: ({ choices, into }: Pick<TakeoverList, 'choices' | 'into'>) => api.makeTakeoverList(choices, into),
    ...options,
  })
  const stop = useMutation({ mutationFn: (id: number) => api.stopTakeoverList(id), ...options })
  const { list, newest, waits, outdated } = page.data ?? { list: null, newest: null, waits: false, outdated: false }
  const making = newest?.state === 'making'
  const busy = making || begin.isPending
  return (
    <Card>
      <CardHeader>
        <CardTitle>What AlphaReign will do with your files</CardTitle>
        <CardDescription>
          {page.data && !waits
            ? 'Nothing waits to be taken over. This shows what AlphaReign does with your files by the rules of today. It is only for looking: nothing is started here.'
            : 'For every file that came in from the old apps: whether it stays as it is, or is renamed, moved, replaced or deleted once AlphaReign looks after it. It is only a list. Nothing happens before you press Go below.'}
        </CardDescription>
      </CardHeader>
      <CardContent className="grid gap-4">
        {page.isPending && <Skeleton className="h-16 w-full" />}
        {page.isError && <p className="text-sm text-destructive">Could not load the list: {page.error.message}</p>}
        {page.data && (
          <div className="grid gap-2">
            <div className="flex flex-wrap items-center gap-3">
              <Button
                variant={list ? 'outline' : 'default'}
                disabled={busy}
                onClick={() => begin.mutate({ choices: list?.choices ?? {}, into: list?.into ?? {} })}
              >
                {busy ? <Loader2Icon className="animate-spin" /> : <ListChecksIcon />} {list ? 'Make the list again' : 'Make the list'}
              </Button>
              {making && (
                <Button variant="outline" disabled={stop.isPending} onClick={() => stop.mutate(newest.id)}>
                  <SquareIcon /> Stop
                </Button>
              )}
              {list && <span className="text-xs text-muted-foreground">Made {when(list.createdAt)}</span>}
            </div>
            {making && (
              <p role="status" className="text-sm text-muted-foreground">
                {newest.step ?? 'Beginning'}. Nothing but the list is written.
              </p>
            )}
            {newest?.state === 'failed' && newest.error && (
              <p className="text-sm break-words text-destructive">The last list did not get ready: {newest.error}</p>
            )}
            {outdated && !making && <p className="text-sm text-muted-foreground">More was imported since this list was made. Make it again to see that too.</p>}
          </div>
        )}
        {list?.summary && <Ready key={list.id} list={list} summary={list.summary} busy={busy} onAgain={(choices, into) => begin.mutate({ choices, into })} />}
      </CardContent>
    </Card>
  )
}
