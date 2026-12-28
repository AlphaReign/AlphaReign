import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { ArrowDownIcon, ArrowUpIcon, PlusIcon, XIcon } from 'lucide-react'
import { useId, useState, type FormEvent } from 'react'
import { toast } from 'sonner'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Switch } from '@/components/ui/switch'
import { TypeSettingsFields } from '@/components/type-settings'
import { LibraryVersions } from '@/components/versions'
import { TYPE_SETTINGS_TITLE } from '@/lib/type-settings'
import { api, type Conversion, type Library, type TitleDetail, type TypeSettings } from '@/lib/api'
import { selectClass } from '@/lib/styles'

/** Names a dubbed release goes by. One of them in the release name is enough. */
const DUBBED = 'Dub | Dubbed | Dual Audio | Multi Audio'

/** A list of words that can be added to and removed from, and put in order when the order has a meaning. */
function EntryList({
  label,
  placeholder,
  entries,
  most,
  ordered,
  busy,
  suggestions = [],
  onChange,
}: {
  label: string
  placeholder: string
  entries: string[]
  most: number
  ordered: boolean
  busy: boolean
  suggestions?: { label: string; entry: string }[]
  onChange: (entries: string[], done?: () => void) => void
}) {
  const inputId = useId()
  const [draft, setDraft] = useState('')
  const move = (index: number, by: number) => {
    const next = [...entries]
    const [entry] = next.splice(index, 1)
    next.splice(index + by, 0, entry)
    onChange(next)
  }
  const has = (entry: string) => entries.some((known) => known.toLowerCase() === entry.toLowerCase())
  function add(event: FormEvent) {
    event.preventDefault()
    const entry = draft.trim()
    if (entry === '') return
    if (has(entry)) {
      toast.error(`${entry} is already in the list`)
      return
    }
    onChange([...entries, entry], () => setDraft(''))
  }
  const open = suggestions.filter((s) => !has(s.entry))
  return (
    <div className="grid gap-2">
      {entries.length > 0 && (
        <ol className="grid gap-1.5">
          {entries.map((entry, index) => (
            <li key={entry} className="flex items-center gap-2 rounded-lg bg-muted/50 py-1 pr-1 pl-3 text-sm">
              {ordered && <span className="w-5 text-xs text-muted-foreground tabular-nums">{index + 1}</span>}
              <span className="min-w-0 flex-1 truncate">{entry}</span>
              {ordered && (
                <>
                  <Button variant="ghost" size="icon-sm" aria-label={`Move ${entry} up`} disabled={busy || index === 0} onClick={() => move(index, -1)}>
                    <ArrowUpIcon />
                  </Button>
                  <Button
                    variant="ghost"
                    size="icon-sm"
                    aria-label={`Move ${entry} down`}
                    disabled={busy || index === entries.length - 1}
                    onClick={() => move(index, 1)}
                  >
                    <ArrowDownIcon />
                  </Button>
                </>
              )}
              <Button
                variant="ghost"
                size="icon-sm"
                aria-label={`Remove ${entry}`}
                disabled={busy}
                onClick={() => onChange(entries.filter((_, i) => i !== index))}
              >
                <XIcon />
              </Button>
            </li>
          ))}
        </ol>
      )}
      {entries.length < most && (
        <form onSubmit={add} className="flex flex-wrap items-end gap-2">
          <div className="grid min-w-48 flex-1 gap-1.5">
            <Label htmlFor={inputId}>{label}</Label>
            <Input id={inputId} maxLength={120} placeholder={placeholder} value={draft} onChange={(e) => setDraft(e.target.value)} />
          </div>
          <Button type="submit" variant="outline" disabled={busy || draft.trim() === ''}>
            <PlusIcon /> Add
          </Button>
          {open.map((suggestion) => (
            <Button key={suggestion.entry} type="button" variant="ghost" disabled={busy} onClick={() => onChange([...entries, suggestion.entry])}>
              <PlusIcon /> {suggestion.label}
            </Button>
          ))}
        </form>
      )}
    </div>
  )
}

interface Lists {
  preferences: string[]
  required: string[]
  forbidden: string[]
  sameGroup?: boolean
}

/** The two lists, for a library or for one title. */
function PreferenceLists({
  value,
  mostPreferences,
  busy,
  about,
  onSave,
}: {
  value: Lists
  mostPreferences: number
  busy: boolean
  /** What the lists belong to and how they relate to other lists. */
  about: string
  onSave: (change: Partial<Lists>, done?: () => void) => void
}) {
  const switchId = useId()
  return (
    <div className="grid gap-5 rounded-xl border border-border/60 p-4">
      <div className="grid gap-2">
        <div>
          <p className="text-sm font-medium">Preferred</p>
          <p className="text-xs text-muted-foreground">
            Release groups, words or languages as they are written in release names, the best first. AlphaReign takes the release that matches the highest
            entry, also before a better quality. Write several names with | between them when they mean the same to you. {about}
          </p>
        </div>
        <EntryList
          label="Add a group, word or language"
          placeholder="SubsPlease"
          entries={value.preferences}
          most={mostPreferences}
          ordered
          busy={busy}
          suggestions={[{ label: 'Dubbed', entry: DUBBED }]}
          onChange={(preferences, done) => onSave({ preferences }, done)}
        />
      </div>
      <div className="grid gap-2">
        <div>
          <p className="text-sm font-medium">Must have</p>
          <p className="text-xs text-muted-foreground">
            A release without every entry here is not taken, and AlphaReign goes on looking until one comes out. Write several names with | between them when
            one of them is enough.
          </p>
        </div>
        <EntryList
          label="Add a requirement"
          placeholder="Dual Audio"
          entries={value.required}
          most={8}
          ordered={false}
          busy={busy}
          suggestions={[{ label: 'Dubbed', entry: DUBBED }]}
          onChange={(required, done) => onSave({ required }, done)}
        />
      </div>
      <div className="grid gap-2">
        <div>
          <p className="text-sm font-medium">Must not have</p>
          <p className="text-xs text-muted-foreground">A release with any entry here is not taken: a group you do not trust, a language, a format.</p>
        </div>
        <EntryList
          label="Add a word or a group"
          placeholder="HDCAM"
          entries={value.forbidden}
          most={8}
          ordered={false}
          busy={busy}
          onChange={(forbidden, done) => onSave({ forbidden }, done)}
        />
      </div>
      {value.sameGroup !== undefined && (
        <div className="flex items-start justify-between gap-4">
          <div>
            <Label htmlFor={switchId}>Keep a season with one release group</Label>
            <p className="text-xs text-muted-foreground">
              Later episodes are taken from the group the season started with, before anything in the preferred list. An episode that had to come from another
              group is replaced when that group’s release comes out.
            </p>
          </div>
          <Switch id={switchId} checked={value.sameGroup} disabled={busy} onCheckedChange={(sameGroup) => onSave({ sameGroup })} />
        </div>
      )}
    </div>
  )
}

/** The indexers a library prefers, in order, and whether it searches only those. */
function LibraryIndexers({ library, onSaved }: { library: Library; onSaved: (library: Library) => void }) {
  const switchId = useId()
  const selectId = useId()
  const [pick, setPick] = useState('')
  const all = useQuery({ queryKey: ['indexers'], queryFn: api.indexers })
  const known = all.data?.indexers ?? []
  const save = useMutation({
    mutationFn: (change: { indexers?: number[]; indexersOnly?: boolean }) =>
      api.setLibraryIndexers(library.id, { indexers: change.indexers ?? library.indexers, indexersOnly: change.indexersOnly ?? library.indexersOnly }),
    onSuccess: ({ library: saved }) => onSaved(saved),
    onError: (error) => toast.error(error.message),
  })
  const chosen = library.indexers
  const name = (id: number) => known.find((indexer) => indexer.id === id)?.name ?? 'An indexer that was removed'
  const rest = known.filter((indexer) => !chosen.includes(indexer.id))
  const move = (index: number, by: number) => {
    const next = [...chosen]
    const [id] = next.splice(index, 1)
    next.splice(index + by, 0, id)
    save.mutate({ indexers: next })
  }
  function add(event: FormEvent) {
    event.preventDefault()
    if (pick === '') return
    save.mutate({ indexers: [...chosen, Number(pick)] }, { onSuccess: () => setPick('') })
  }
  if (known.length === 0) return null
  return (
    <div className="grid gap-2">
      <div>
        <p className="text-sm font-medium">Indexers</p>
        <p className="text-xs text-muted-foreground">
          The indexers this library likes best, the best first. Among releases that are otherwise equal, the one from the highest indexer is taken. Usenet still
          comes before a torrent. With an empty list every indexer counts the same.
        </p>
      </div>
      {chosen.length > 0 && (
        <ol className="grid gap-1.5">
          {chosen.map((id, index) => (
            <li key={id} className="flex items-center gap-2 rounded-lg bg-muted/50 py-1 pr-1 pl-3 text-sm">
              <span className="w-5 text-xs text-muted-foreground tabular-nums">{index + 1}</span>
              <span className="min-w-0 flex-1 truncate">{name(id)}</span>
              <Button
                variant="ghost"
                size="icon-sm"
                aria-label={`Move ${name(id)} up`}
                disabled={save.isPending || index === 0}
                onClick={() => move(index, -1)}
              >
                <ArrowUpIcon />
              </Button>
              <Button
                variant="ghost"
                size="icon-sm"
                aria-label={`Move ${name(id)} down`}
                disabled={save.isPending || index === chosen.length - 1}
                onClick={() => move(index, 1)}
              >
                <ArrowDownIcon />
              </Button>
              <Button
                variant="ghost"
                size="icon-sm"
                aria-label={`Remove ${name(id)}`}
                disabled={save.isPending}
                onClick={() => {
                  const next = chosen.filter((_, i) => i !== index)
                  // With no indexer left there is nothing to search "only" in.
                  save.mutate({ indexers: next, indexersOnly: next.length > 0 && library.indexersOnly })
                }}
              >
                <XIcon />
              </Button>
            </li>
          ))}
        </ol>
      )}
      {rest.length > 0 && (
        <form onSubmit={add} className="flex flex-wrap items-end gap-2">
          <div className="grid min-w-48 flex-1 gap-1.5">
            <Label htmlFor={selectId}>Add an indexer</Label>
            <select id={selectId} className={selectClass} value={pick} onChange={(e) => setPick(e.target.value)}>
              <option value="">Choose…</option>
              {rest.map((indexer) => (
                <option key={indexer.id} value={indexer.id}>
                  {indexer.name}
                </option>
              ))}
            </select>
          </div>
          <Button type="submit" variant="outline" disabled={save.isPending || pick === ''}>
            <PlusIcon /> Add
          </Button>
        </form>
      )}
      <div className="flex items-start justify-between gap-4">
        <div>
          <Label htmlFor={switchId}>Search only these indexers</Label>
          <p className="text-xs text-muted-foreground">The other indexers are not asked for titles in this library.</p>
        </div>
        <Switch
          id={switchId}
          checked={library.indexersOnly}
          disabled={save.isPending || chosen.length === 0}
          onCheckedChange={(indexersOnly) => save.mutate({ indexersOnly })}
        />
      </div>
    </div>
  )
}

/** Whether a series or anime library puts episodes in season folders. */
function SeasonFolders({ library, onSaved }: { library: Library; onSaved: (library: Library) => void }) {
  const switchId = useId()
  const save = useMutation({
    mutationFn: (seasonFolders: boolean) => api.setSeasonFolders(library.id, seasonFolders),
    onSuccess: ({ library: saved }) => onSaved(saved),
    onError: (error) => toast.error(error.message),
  })
  return (
    <div className="flex items-start justify-between gap-4">
      <div>
        <Label htmlFor={switchId}>Season folders</Label>
        <p className="text-xs text-muted-foreground">
          Episodes go in “Season 01”, “Season 02” and so on. Turned off, they go straight in the folder of the series. Files that are there already are not
          moved.
        </p>
      </div>
      <Switch id={switchId} checked={library.seasonFolders} disabled={save.isPending} onCheckedChange={(checked) => save.mutate(checked)} />
    </div>
  )
}

/** Whether a just-in-time library fetches and keeps a whole season at a time. */
function BySeason({ library, onSaved }: { library: Library; onSaved: (library: Library) => void }) {
  const switchId = useId()
  const queryClient = useQueryClient()
  const save = useMutation({
    mutationFn: (bySeason: boolean) => api.setBySeason(library.id, bySeason),
    onSuccess: ({ library: saved }) => {
      onSaved(saved)
      for (const queryKey of [['title'], ['titles'], ['home']]) void queryClient.invalidateQueries({ queryKey })
    },
    onError: (error) => toast.error(error.message),
  })
  return (
    <div className="flex items-start justify-between gap-4">
      <div>
        <Label htmlFor={switchId}>A season at a time</Label>
        <p className="text-xs text-muted-foreground">
          For just-in-time. AlphaReign fetches the whole season you are watching, as one season pack when there is one, and keeps it until you have watched all
          of it. The next season starts to download when two episodes are left. Turned off, AlphaReign keeps a few episodes ahead and removes each one after you
          watch it.
        </p>
      </div>
      <Switch id={switchId} checked={library.bySeason} disabled={save.isPending} onCheckedChange={(checked) => save.mutate(checked)} />
    </div>
  )
}

const NO_CHANGE: Conversion = { video: 'keep', maxHeight: 0, audio: 'keep', container: 'mkv', quality: 'medium' }

/** How a library converts new videos with ffmpeg. Off unless switched on. */
function Convert({ library, onSaved }: { library: Library; onSaved: (library: Library) => void }) {
  const switchId = useId()
  const save = useMutation({
    mutationFn: (convert: Conversion | null) => api.setConversion(library.id, convert),
    onSuccess: ({ library: saved }) => onSaved(saved),
    onError: (error) => toast.error(error.message),
  })
  const convert = library.convert
  const set = (change: Partial<Conversion>) => {
    const next = { ...(convert ?? NO_CHANGE), ...change }
    // A picture cannot be made smaller and kept as it is.
    if (next.video === 'keep') next.maxHeight = 0
    save.mutate(next)
  }
  const choice = (label: string, value: string, onChange: (value: string) => void, options: [string, string][], disabled = false) => (
    <label className="grid gap-1.5 text-sm">
      <span className="font-medium">{label}</span>
      <select className={selectClass} value={value} disabled={save.isPending || disabled} onChange={(e) => onChange(e.target.value)}>
        {options.map(([option, text]) => (
          <option key={option} value={option}>
            {text}
          </option>
        ))}
      </select>
    </label>
  )
  return (
    <div className="grid gap-3">
      <div className="flex items-start justify-between gap-4">
        <div>
          <Label htmlFor={switchId}>Convert new videos</Label>
          <p className="text-xs text-muted-foreground">
            After a video comes in, AlphaReign converts it with ffmpeg, which must be installed. Only what differs is changed. Videos that are here already stay
            as they are. A conversion takes long and loses a little picture quality.
          </p>
        </div>
        <Switch id={switchId} checked={convert !== null} disabled={save.isPending} onCheckedChange={(on) => save.mutate(on ? NO_CHANGE : null)} />
      </div>
      {convert && (
        <div className="grid gap-3 sm:grid-cols-2 lg:grid-cols-5">
          {choice('Video', convert.video, (video) => set({ video: video as Conversion['video'] }), [
            ['keep', 'Keep as it is'],
            ['h264', 'H.264 (plays everywhere)'],
            ['h265', 'H.265 (smaller files)'],
          ])}
          {choice(
            'Largest picture',
            String(convert.maxHeight),
            (height) => set({ maxHeight: Number(height) }),
            [
              ['0', 'Keep as it is'],
              ['2160', '4K'],
              ['1080', '1080p'],
              ['720', '720p'],
              ['480', '480p'],
            ],
            convert.video === 'keep',
          )}
          {choice(
            'Quality',
            convert.quality,
            (quality) => set({ quality: quality as Conversion['quality'] }),
            [
              ['high', 'High (larger)'],
              ['medium', 'Medium'],
              ['small', 'Small files'],
            ],
            convert.video === 'keep',
          )}
          {choice('Sound', convert.audio, (audio) => set({ audio: audio as Conversion['audio'] }), [
            ['keep', 'Keep as it is'],
            ['aac', 'AAC stereo'],
            ['ac3', 'AC3 surround'],
          ])}
          {choice('File type', convert.container, (container) => set({ container: container as Conversion['container'] }), [
            ['mkv', 'MKV'],
            ['mp4', 'MP4'],
          ])}
        </div>
      )}
    </div>
  )
}

/** The subtitle languages of one library, when they differ from the setting for all. */
function SubtitleLanguages({ library, onSaved }: { library: Library; onSaved: (library: Library) => void }) {
  const [text, setText] = useState(library.subtitleLanguages ?? '')
  const id = useId()
  const save = useMutation({
    mutationFn: () => api.setSubtitleLanguages(library.id, text.trim() === '' ? null : text.trim()),
    onSuccess: ({ library: saved }) => {
      toast.success('Saved')
      onSaved(saved)
    },
    onError: (error) => toast.error(error.message),
  })
  return (
    <form
      className="grid gap-2"
      onSubmit={(event) => {
        event.preventDefault()
        save.mutate()
      }}
    >
      <div>
        <Label htmlFor={id}>Subtitle languages</Label>
        <p className="text-xs text-muted-foreground">Codes with commas between, such as en, nl. Empty takes the languages from Settings, Subtitles.</p>
      </div>
      <div className="flex gap-2">
        <Input id={id} className="max-w-xs" placeholder="Default" value={text} onChange={(e) => setText(e.target.value)} />
        <Button type="submit" size="sm" variant="outline" disabled={save.isPending || text.trim() === (library.subtitleLanguages ?? '')}>
          Save
        </Button>
      </div>
    </form>
  )
}

/** The settings only this type of library has, saved at each change. */
function TypeSettingsPanel({ library, onSaved }: { library: Library; onSaved: (library: Library) => void }) {
  const save = useMutation({
    mutationFn: (settings: TypeSettings) => api.setTypeSettings(library.id, settings),
    onSuccess: ({ library: saved }) => onSaved(saved),
    onError: (error) => toast.error(error.message),
  })
  return (
    <div className="grid gap-4 rounded-xl border border-border/60 p-4">
      <p className="text-sm font-medium">{TYPE_SETTINGS_TITLE[library.kind]}</p>
      <TypeSettingsFields kind={library.kind} value={library.typeSettings} lazy disabled={save.isPending} onChange={(next) => save.mutate(next)} />
    </div>
  )
}

/** What a library prefers and requires of a release, its indexers, and how it lays out its folders. */
export function LibraryPreferences({ library, advanced }: { library: Library; advanced: boolean }) {
  const queryClient = useQueryClient()
  const put = (saved: Library) =>
    queryClient.setQueryData<{ libraries: Library[] }>(['libraries'], (old) =>
      old ? { libraries: old.libraries.map((l) => (l.id === saved.id ? saved : l)) } : old,
    )
  const save = useMutation({
    mutationFn: (change: Partial<Lists>) =>
      api.setReleasePreferences(library.id, {
        preferences: change.preferences ?? library.preferences,
        required: change.required ?? library.required,
        forbidden: change.forbidden ?? library.forbidden,
        sameGroup: change.sameGroup ?? library.sameGroup,
      }),
    onSuccess: ({ library: saved }) => put(saved),
    onError: (error) => toast.error(error.message),
  })
  const episodes = library.kind === 'series' || library.kind === 'anime'
  return (
    <div className="grid gap-3">
      <TypeSettingsPanel library={library} onSaved={put} />
      <PreferenceLists
        value={{
          preferences: library.preferences,
          required: library.required,
          forbidden: library.forbidden,
          sameGroup: episodes ? library.sameGroup : undefined,
        }}
        mostPreferences={12}
        busy={save.isPending}
        about="A title can have a list of its own, which comes before this one."
        onSave={(change, done) => save.mutate(change, { onSuccess: done })}
      />
      <div className="grid gap-5 rounded-xl border border-border/60 p-4">
        {(advanced || library.indexers.length > 0) && <LibraryIndexers library={library} onSaved={put} />}
        {episodes && <SeasonFolders library={library} onSaved={put} />}
        {episodes && library.retention === 'jit' && <BySeason library={library} onSaved={put} />}
        {library.kind !== 'music' && (advanced || library.subtitleLanguages !== null) && <SubtitleLanguages library={library} onSaved={put} />}
        {library.kind !== 'music' && <LibraryVersions libraryId={library.id} />}
        {library.convert !== null && <Convert library={library} onSaved={put} />}
        {!advanced && <p className="text-xs text-muted-foreground">Press “Show advanced” at the top for this library’s indexers.</p>}
      </div>
    </div>
  )
}

/** What one title prefers and requires of a release, on top of its library's lists. */
export function TitlePreferences({ title }: { title: TitleDetail }) {
  const queryClient = useQueryClient()
  const save = useMutation({
    mutationFn: (change: Partial<Lists>) =>
      api.setTitlePreferences(title.id, {
        preferences: change.preferences ?? title.preferences,
        required: change.required ?? title.required,
        forbidden: change.forbidden ?? title.forbidden,
      }),
    onSuccess: () => queryClient.invalidateQueries({ queryKey: ['title'] }),
    onError: (error) => toast.error(error.message),
  })
  return (
    <PreferenceLists
      value={{ preferences: title.preferences, required: title.required, forbidden: title.forbidden }}
      mostPreferences={8}
      busy={save.isPending}
      about="This list is for this title only and comes before its library’s list."
      onSave={(change, done) => save.mutate(change, { onSuccess: done })}
    />
  )
}
