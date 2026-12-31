import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { ChevronDownIcon, Loader2Icon, PlusIcon, SearchIcon, Trash2Icon } from 'lucide-react'
import { useId, useState, type FormEvent } from 'react'
import { Link } from 'react-router-dom'
import { toast } from 'sonner'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Switch } from '@/components/ui/switch'
import { api, fileRulesApi, versionsApi, type FileCase, type FileRule, type FileRuleFound, type FileRuleInput } from '@/lib/api'
import { ACTIONS, CONDITIONS, caseWords, conditionWords, convertingHelps, firstValue, leftWords, startWords, stateWords, takeWords } from '@/lib/file-rules'
import { formatBytes, formatRelative } from '@/lib/format'
import { selectClass } from '@/lib/styles'

const NEW: FileRuleInput = { name: '', condition: 'codec', value: 'av1', action: 'mark', profileId: null, libraryIds: [], enabled: false }

function useAct() {
  const queryClient = useQueryClient()
  return {
    onSuccess: () => {
      for (const queryKey of [['file-rules'], ['blocklist'], ['versions']]) void queryClient.invalidateQueries({ queryKey })
    },
    onError: (error: Error) => toast.error(error.message),
  }
}

const inputOf = ({ name, condition, value, action, profileId, libraryIds, enabled }: FileRule): FileRuleInput => ({
  name,
  condition,
  value,
  action,
  profileId,
  libraryIds,
  enabled,
})

function episodeOf(row: { seasonNumber: number | null; episodeNumber: number | null }) {
  return row.seasonNumber !== null && row.episodeNumber !== null ? ` S${row.seasonNumber} E${row.episodeNumber}` : ''
}

function RuleForm({ initial, rule, onDone }: { initial: FileRuleInput; rule?: FileRule; onDone: () => void }) {
  const id = useId()
  const act = useAct()
  const [form, setForm] = useState(initial)
  const profiles = useQuery({ queryKey: ['conversion-profiles'], queryFn: versionsApi.profiles, staleTime: 60_000 }).data?.profiles ?? []
  const libraries = (useQuery({ queryKey: ['libraries'], queryFn: api.libraries }).data?.libraries ?? []).filter((l) => l.kind !== 'music')
  const done = () => {
    act.onSuccess()
    onDone()
  }
  const save = useMutation({
    mutationFn: (input: FileRuleInput) => (rule ? fileRulesApi.update(rule.id, input) : fileRulesApi.create(input)),
    onSuccess: done,
    onError: act.onError,
  })
  const remove = useMutation({ mutationFn: () => fileRulesApi.remove(rule!.id), onSuccess: done, onError: act.onError })
  const condition = CONDITIONS.find((c) => c.condition === form.condition)
  const helps = convertingHelps(form.condition)
  function submit(event: FormEvent) {
    event.preventDefault()
    const profileId = form.action !== 'mark' && helps ? (form.profileId ?? profiles[0]?.id ?? null) : form.action === 'mark' ? null : form.profileId
    save.mutate({ ...form, profileId })
  }
  return (
    <form onSubmit={submit} className="grid min-w-0 gap-5 rounded-xl border border-border/60 bg-background/40 p-4">
      {!rule?.readyMade && (
        <>
          <div className="grid max-w-sm gap-1.5">
            <Label htmlFor={`${id}-name`}>Name</Label>
            <Input id={`${id}-name`} required maxLength={60} value={form.name} onChange={(e) => setForm({ ...form, name: e.target.value })} />
          </div>
          <div className="grid gap-4 sm:grid-cols-2">
            <label className="grid content-start gap-1.5 text-sm">
              <span className="font-medium">Files with</span>
              <select
                className={selectClass}
                value={form.condition}
                onChange={(e) => {
                  const next = e.target.value
                  const action = form.action === 'convert' && !convertingHelps(next) ? 'mark' : form.action
                  setForm({ ...form, condition: next, value: firstValue(next), action })
                }}
              >
                {CONDITIONS.map((c) => (
                  <option key={c.condition} value={c.condition}>
                    {c.label}
                  </option>
                ))}
              </select>
            </label>
            {condition?.choices && (
              <label className="grid content-start gap-1.5 text-sm">
                <span className="font-medium">Which</span>
                <select className={selectClass} value={form.value} onChange={(e) => setForm({ ...form, value: e.target.value })}>
                  {condition.choices.map((c) => (
                    <option key={c.value} value={c.value}>
                      {c.label}
                    </option>
                  ))}
                </select>
              </label>
            )}
            {condition?.number && (
              <label className="grid content-start gap-1.5 text-sm">
                <span className="font-medium">How much</span>
                <span className="flex items-center gap-2">
                  <Input
                    type="number"
                    required
                    min={condition.number.least}
                    max={condition.number.most}
                    className="w-24 tabular-nums"
                    value={form.value}
                    onChange={(e) => setForm({ ...form, value: e.target.value })}
                  />
                  {condition.number.unit}
                </span>
              </label>
            )}
          </div>
        </>
      )}
      <fieldset className="grid gap-3">
        <legend className="mb-2 text-sm font-medium">What happens</legend>
        {(['mark', 'convert', 'replace'] as const).map((action) => (
          <label key={action} className={`flex items-start gap-2 text-sm ${action === 'convert' && !helps ? 'opacity-50' : ''}`}>
            <input
              type="radio"
              name={`${id}-action`}
              className="mt-0.5 size-4 shrink-0 accent-[var(--primary)]"
              checked={form.action === action}
              disabled={action === 'convert' && !helps}
              onChange={() =>
                setForm({
                  ...form,
                  action,
                  profileId: action === 'mark' ? null : (form.profileId ?? profiles[0]?.id ?? null),
                })
              }
            />
            <span>
              {ACTIONS[action].label}
              <span className="block text-xs text-muted-foreground">
                {action === 'convert' && !helps ? 'It would not help: what is missing in the file would be missing in the version too.' : ACTIONS[action].help}
              </span>
            </span>
          </label>
        ))}
      </fieldset>
      {form.action !== 'mark' && helps && profiles.length > 0 && (
        <label className="grid max-w-sm content-start gap-1.5 text-sm">
          <span className="font-medium">{form.action === 'convert' ? 'Convert it with' : 'After 7 days without another one, convert it with'}</span>
          <select
            className={selectClass}
            value={form.profileId ?? profiles[0].id}
            onChange={(e) => setForm({ ...form, profileId: Number(e.target.value) })}
          >
            {profiles.map((p) => (
              <option key={p.id} value={p.id}>
                {p.name}
              </option>
            ))}
          </select>
        </label>
      )}
      {libraries.length > 1 && (
        <fieldset className="grid gap-2">
          <legend className="mb-2 text-sm font-medium">Libraries</legend>
          <div className="flex flex-wrap gap-x-5 gap-y-2 text-sm">
            <label className="flex items-center gap-2">
              <input
                type="checkbox"
                className="size-4 accent-[var(--primary)]"
                checked={form.libraryIds.length === 0}
                onChange={() => setForm({ ...form, libraryIds: [] })}
              />
              All
            </label>
            {libraries.map((l) => (
              <label key={l.id} className="flex items-center gap-2">
                <input
                  type="checkbox"
                  className="size-4 accent-[var(--primary)]"
                  checked={form.libraryIds.includes(l.id)}
                  onChange={(e) =>
                    setForm({ ...form, libraryIds: e.target.checked ? [...form.libraryIds, l.id] : form.libraryIds.filter((one) => one !== l.id) })
                  }
                />
                {l.name}
              </label>
            ))}
          </div>
        </fieldset>
      )}
      {rule?.enabled && (
        <p className="text-xs text-muted-foreground">After a change the rule lets go of what it has not done yet, and counts the files that are there anew.</p>
      )}
      <div className="flex flex-wrap gap-2">
        <Button type="submit" disabled={save.isPending}>
          {save.isPending && <Loader2Icon className="animate-spin" />} Save
        </Button>
        <Button type="button" variant="ghost" onClick={onDone}>
          Cancel
        </Button>
        {rule && !rule.readyMade && (
          <Button type="button" variant="ghost" className="ml-auto text-destructive" disabled={remove.isPending} onClick={() => remove.mutate()}>
            <Trash2Icon /> Remove
          </Button>
        )}
      </div>
    </form>
  )
}

/** The files that are there already: counted, listed, and left alone until the second press. */
function Existing({ rule, found }: { rule: FileRule; found: FileRuleFound }) {
  const act = useAct()
  const [open, setOpen] = useState(false)
  const start = useMutation({
    mutationFn: () => fileRulesApi.startExisting(rule.id),
    onSuccess: ({ started }) => {
      toast.success(`${started} ${started === 1 ? 'file is' : 'files are'} taken up by “${rule.name}”.`)
      setOpen(false)
      act.onSuccess()
    },
    onError: act.onError,
  })
  const keep = useMutation({ mutationFn: fileRulesApi.keep, ...act })
  const left = leftWords(found)
  if (found.files === 0) return left ? <p className="pb-2 pl-7 text-xs text-muted-foreground">{left}</p> : null
  return (
    <div className="mb-2 grid gap-2 rounded-lg border border-border/60 p-3 text-sm">
      <div className="flex flex-wrap items-center justify-between gap-x-4 gap-y-2">
        <p className="min-w-0 flex-1 basis-64">
          {found.files} {found.files === 1 ? 'file' : 'files'} in the library {found.files === 1 ? 'is' : 'are'} like that ({formatBytes(found.bytes)}). Nothing
          happens to {found.files === 1 ? 'it' : 'them'} by itself.
        </p>
        <Button size="sm" variant="outline" aria-expanded={open} onClick={() => setOpen(!open)}>
          {open ? 'Close' : 'Show'}
        </Button>
      </div>
      {open && (
        <>
          <ul className="max-h-80 divide-y divide-border/60 overflow-y-auto">
            {found.list.map((file) => (
              <li key={file.mediaFileId} className="flex items-center gap-3 py-2">
                <div className="min-w-0 flex-1">
                  <Link to={`/titles/${file.titleId}`} className="font-medium hover:underline">
                    {file.titleName}
                    {episodeOf(file)}
                  </Link>
                  <p className="text-xs text-muted-foreground">{[file.quality, formatBytes(file.bytes), file.found].filter(Boolean).join(' · ')}</p>
                </div>
                <Button size="sm" variant="ghost" disabled={keep.isPending} onClick={() => keep.mutate(file.mediaFileId)}>
                  Keep it anyway
                </Button>
              </li>
            ))}
          </ul>
          {found.files > found.list.length && <p className="text-xs text-muted-foreground">And {found.files - found.list.length} more.</p>}
          {left && <p className="text-xs text-muted-foreground">{left}</p>}
          <p>{rule.enabled ? startWords(rule, found) : 'Switch the rule on to do something with them.'}</p>
          {rule.enabled && (
            <div>
              <Button size="sm" disabled={start.isPending} onClick={() => start.mutate()}>
                {start.isPending && <Loader2Icon className="animate-spin" />} Start with {found.files === 1 ? 'this file' : `these ${found.files} files`}
              </Button>
            </div>
          )}
        </>
      )}
    </div>
  )
}

const STYLE: Partial<Record<FileCase['state'], string>> = {
  solved: 'bg-emerald-500/15 text-emerald-600 dark:text-emerald-400',
  downloading: 'bg-primary/15 text-primary',
  given_up: 'bg-destructive/15 text-destructive',
}

/** While a new file may be checked the page looks again: often while it is, now and then while one is on its way. */
const whileChecked = (query: { state: { data?: { cases: FileCase[] } } }) => {
  const cases = query.state.data?.cases ?? []
  if (cases.some((c) => c.check)) return 5_000
  return cases.some((c) => c.state === 'downloading') ? 30_000 : false
}

function CaseRow({ row, withTitle }: { row: FileCase; withTitle: boolean }) {
  const act = useAct()
  const keep = useMutation({ mutationFn: () => fileRulesApi.keep(row.mediaFileId), ...act })
  const again = useMutation({ mutationFn: () => fileRulesApi.doNotKeep(row.mediaFileId), ...act })
  const search = useMutation({ mutationFn: () => fileRulesApi.searchAgain(row.mediaFileId), ...act })
  const take = useMutation({ mutationFn: () => fileRulesApi.takeShorter(row.mediaFileId), ...act })
  const ready = row.state === 'converting' && row.versionState === 'ready'
  const next =
    row.state === 'searching' && row.nextSearchAt !== null && row.nextSearchAt > row.updatedAt ? ` Next search ${formatRelative(row.nextSearchAt)}.` : ''
  return (
    <li className="flex flex-wrap items-center gap-x-3 gap-y-2 py-3 text-sm">
      <Badge variant="secondary" className={`sm:w-36 ${ready ? STYLE.solved : (STYLE[row.state] ?? 'bg-muted text-muted-foreground')}`}>
        {stateWords(row)}
      </Badge>
      <div className="min-w-0 flex-1 basis-full sm:basis-52">
        <p className="font-medium">
          {withTitle ? (
            <Link to={`/titles/${row.titleId}`} className="hover:underline">
              {row.titleName}
              {episodeOf(row)}
            </Link>
          ) : (
            episodeOf(row).trim() || row.ruleName || 'This file'
          )}
        </p>
        <p className="text-xs break-words text-muted-foreground">
          {withTitle && row.ruleName && row.state !== 'kept' ? `${row.ruleName} · ` : ''}
          {caseWords(row)}
          {next}
        </p>
        {row.check && (
          <div className="mt-2 h-1 max-w-sm overflow-hidden rounded-full bg-muted">
            <div className="h-full rounded-full bg-primary" style={{ width: `${row.check.progress * 100}%` }} />
          </div>
        )}
        {row.offer && (
          <Button variant="outline" size="sm" className="mt-2" disabled={take.isPending} onClick={() => take.mutate()}>
            {takeWords(row.offer)}
          </Button>
        )}
      </div>
      {(row.state === 'searching' || row.state === 'given_up') && (
        <Button variant="ghost" size="sm" disabled={search.isPending} onClick={() => search.mutate()}>
          <SearchIcon /> {row.state === 'given_up' ? 'Try three more' : 'Search now'}
        </Button>
      )}
      {row.state === 'kept' ? (
        <Button variant="ghost" size="sm" disabled={again.isPending} onClick={() => again.mutate()}>
          Apply the rules again
        </Button>
      ) : (
        row.state !== 'solved' && (
          <Button variant="ghost" size="sm" disabled={keep.isPending} onClick={() => keep.mutate()}>
            Keep it anyway
          </Button>
        )
      )}
    </li>
  )
}

function Cases({ rows, withTitle = false }: { rows: FileCase[]; withTitle?: boolean }) {
  const [all, setAll] = useState(false)
  const shown = all ? rows : rows.slice(0, 8)
  return (
    <>
      <ul className="divide-y divide-border/60">
        {shown.map((row) => (
          <CaseRow key={row.mediaFileId} row={row} withTitle={withTitle} />
        ))}
      </ul>
      {rows.length > shown.length && (
        <Button variant="ghost" size="sm" onClick={() => setAll(true)}>
          Show {rows.length - shown.length} more
        </Button>
      )}
    </>
  )
}

/** Rules for files that are not wanted, what they would meet, and what became of the files they met. */
export function FileRulesCard() {
  const act = useAct()
  const rules = useQuery({ queryKey: ['file-rules', 'rules'], queryFn: fileRulesApi.rules })
  const found = useQuery({ queryKey: ['file-rules', 'found'], queryFn: fileRulesApi.found })
  const cases = useQuery({ queryKey: ['file-rules', 'cases'], queryFn: fileRulesApi.cases, refetchInterval: whileChecked })
  const [open, setOpen] = useState<number | null>(null)
  const [adding, setAdding] = useState(false)
  const turn = useMutation({
    mutationFn: ({ rule, enabled }: { rule: FileRule; enabled: boolean }) => fileRulesApi.update(rule.id, { ...inputOf(rule), enabled }),
    ...act,
  })
  return (
    <Card className="bg-card/60 backdrop-blur">
      <CardHeader>
        <CardTitle>Unwanted files</CardTitle>
        <CardDescription>
          A rule looks at every file that is downloaded from now on. Files that are there already are only counted, until you start with them. A release you choose
          by hand and a file you keep are left alone.
        </CardDescription>
      </CardHeader>
      <CardContent className="grid min-w-0 grid-cols-1 gap-3">
        {rules.isError && <p className="text-sm text-destructive">Could not load the rules: {rules.error.message}</p>}
        {(rules.data?.rules ?? []).map((rule) => {
          const there = found.data?.found.find((f) => f.ruleId === rule.id)
          return (
            <div key={rule.id} className="min-w-0">
              <div className="flex items-center gap-3">
                <button
                  type="button"
                  aria-expanded={open === rule.id}
                  onClick={() => setOpen(open === rule.id ? null : rule.id)}
                  className="flex min-w-0 flex-1 items-center gap-3 rounded-lg py-2 text-left outline-none focus-visible:ring-2 focus-visible:ring-ring"
                >
                  <ChevronDownIcon
                    className={`size-4 shrink-0 text-muted-foreground transition-transform ${open === rule.id ? '' : '-rotate-90'}`}
                    aria-hidden
                  />
                  <span className="min-w-0 flex-1">
                    <span className="block font-medium">{rule.name}</span>
                    <span className="block text-xs text-muted-foreground">
                      {conditionWords(rule)} · {ACTIONS[rule.action].label}
                    </span>
                  </span>
                </button>
                <Switch
                  aria-label={`The rule ${rule.name}`}
                  checked={rule.enabled}
                  disabled={turn.isPending}
                  onCheckedChange={(enabled) => turn.mutate({ rule, enabled })}
                />
              </div>
              {there && <Existing rule={rule} found={there} />}
              {open === rule.id && <RuleForm key={JSON.stringify(rule)} initial={inputOf(rule)} rule={rule} onDone={() => setOpen(null)} />}
            </div>
          )
        })}
        {adding ? (
          <RuleForm initial={NEW} onDone={() => setAdding(false)} />
        ) : (
          <div>
            <Button variant="outline" onClick={() => setAdding(true)}>
              <PlusIcon /> Add a rule
            </Button>
          </div>
        )}
        {(cases.data?.cases.length ?? 0) > 0 && (
          <div className="border-t border-border/60 pt-4">
            <p className="text-sm font-medium">Files the rules met</p>
            <Cases rows={cases.data!.cases} withTitle />
          </div>
        )}
      </CardContent>
    </Card>
  )
}

/** What the rules did with a title's files, and whether they hold for it. */
export function TitleFileRules({ titleId }: { titleId: number }) {
  const act = useAct()
  const title = useQuery({ queryKey: ['file-rules', 'title', titleId], queryFn: () => fileRulesApi.title(titleId), refetchInterval: whileChecked })
  const rules = useQuery({ queryKey: ['file-rules', 'rules'], queryFn: fileRulesApi.rules })
  const turn = useMutation({ mutationFn: (on: boolean) => fileRulesApi.setTitle(titleId, on), ...act })
  if (!title.data || !rules.data) return null
  // Nobody uses rules: nothing to say here.
  if (title.data.on && title.data.cases.length === 0 && !rules.data.rules.some((rule) => rule.enabled)) return null
  return (
    <div className="grid gap-3 rounded-xl border border-border/60 p-4">
      <label className="flex items-start justify-between gap-4">
        <span className="min-w-0 flex-1">
          <span className="block text-sm font-medium">Rules for unwanted files</span>
          <span className="block text-xs text-muted-foreground">
            {title.data.on ? 'They hold for this title, as set under Settings, Quality.' : 'They do not hold for this title: its files stay as they are.'}
          </span>
        </span>
        <Switch aria-label="Rules for unwanted files" checked={title.data.on} disabled={turn.isPending} onCheckedChange={(on) => turn.mutate(on)} />
      </label>
      {title.data.cases.length > 0 && <Cases rows={title.data.cases} />}
    </div>
  )
}
