import { AssignFile } from '@/components/assign-file'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import {
  FilmIcon,
  FolderSearchIcon,
  ListOrderedIcon,
  PenLineIcon,
  Loader2Icon,
  MusicIcon,
  PencilIcon,
  PlusIcon,
  SparklesIcon,
  StarIcon,
  Trash2Icon,
  TvIcon,
} from 'lucide-react'
import { useId, useState, type FormEvent } from 'react'
import { toast } from 'sonner'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { LibraryPreferences } from '@/components/release-preferences'
import { RenamePanel } from '@/components/rename-panel'
import { TypeSettingsFields } from '@/components/type-settings'
import { TYPE_SETTINGS_DEFAULT, TYPE_SETTINGS_TITLE } from '@/lib/type-settings'
import { api, type Library, type LibraryKind, type QualityProfile, type Retention, type TypeSettings } from '@/lib/api'
import { formatRelative } from '@/lib/format'
import { selectClass } from '@/lib/styles'
import { toJustInTime } from '@/lib/to-just-in-time'
import { cn } from '@/lib/utils'
import { Switch } from '@/components/ui/switch'

const KIND_LABEL: Record<LibraryKind, string> = { movie: 'Movies', series: 'Series', anime: 'Anime', music: 'Music' }

function LibraryRow({
  library,
  profiles: allProfiles,
  jitEnabled,
  advanced,
  sameKind,
}: {
  library: Library
  profiles: QualityProfile[]
  jitEnabled: boolean
  advanced: boolean
  /** How many libraries hold this kind. With more than one, one of them is the default. */
  sameKind: number
}) {
  // Without the advanced view only the four levels show, plus the library's own profile if it has another.
  const profiles = advanced ? allProfiles : allProfiles.filter((p) => p.builtIn || p.id === library.qualityProfileId)
  const queryClient = useQueryClient()
  const refresh = () => void queryClient.invalidateQueries({ queryKey: ['libraries'] })
  const update = useMutation({
    mutationFn: (change: { retention?: Retention; qualityProfileId?: number }) =>
      api.updateLibrary(library.id, {
        retention: change.retention ?? library.retention,
        keepAhead: library.keepAhead,
        qualityProfileId: change.qualityProfileId ?? library.qualityProfileId,
      }),
    onSuccess: () => {
      toast.success('Saved')
      refresh()
    },
    onError: (error) => toast.error(error.message),
  })
  const remove = useMutation({
    mutationFn: () => api.deleteLibrary(library.id, library.titleCount > 0),
    onSuccess: () => {
      toast.success(`Removed ${library.name}`)
      refresh()
    },
    onError: (error) => toast.error(error.message),
  })
  const makeDefault = useMutation({
    mutationFn: () => api.setDefaultLibrary(library.id),
    onSuccess: () => {
      toast.success(`New ${KIND_LABEL[library.kind].toLowerCase()} now go in ${library.name}`)
      refresh()
    },
    onError: (error) => toast.error(error.message),
  })
  // The name can be changed; the folder stays where it is.
  const [newName, setNewName] = useState<string | null>(null)
  const rename = useMutation({
    mutationFn: (name: string) => api.renameLibrary(library.id, name),
    onSuccess: () => {
      setNewName(null)
      refresh()
    },
    onError: (error) => toast.error(error.message),
  })
  const canJit = jitEnabled && library.kind !== 'music'
  // Looking through the folder is a job; while it runs the result is asked for every two seconds.
  const scan = useQuery({
    queryKey: ['library-scan', library.id],
    queryFn: () => api.lastScan(library.id),
    refetchInterval: (query) => (['queued', 'running'].includes(query.state.data?.scan?.state ?? '') ? 2000 : false),
  })
  const startScan = useMutation({
    mutationFn: () => api.scanLibrary(library.id),
    onSuccess: () => void scan.refetch(),
    onError: (error) => toast.error(error.message),
  })
  const last = scan.data?.scan
  const scanning = startScan.isPending || last?.state === 'queued' || last?.state === 'running'
  const [showMisses, setShowMisses] = useState(false)
  // The file being tied to a title by hand, and the ones that were: they leave the list.
  const [assigning, setAssigning] = useState<string | null>(null)
  const [assigned, setAssigned] = useState<string[]>([])
  const [showPreferences, setShowPreferences] = useState(false)
  const [showRename, setShowRename] = useState(false)
  const preferenceCount = library.preferences.length + library.required.length + library.indexers.length
  return (
    <li className="grid gap-3 py-4">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div className="min-w-0">
          {newName !== null && (
            <form
              className="mb-1 flex flex-wrap items-center gap-2"
              onSubmit={(event) => {
                event.preventDefault()
                rename.mutate(newName)
              }}
            >
              <Input
                aria-label={`New name for ${library.name}`}
                autoFocus
                required
                maxLength={64}
                className="h-8 w-56"
                value={newName}
                onChange={(e) => setNewName(e.target.value)}
              />
              <Button type="submit" size="sm" disabled={rename.isPending}>
                Save
              </Button>
              <Button type="button" size="sm" variant="ghost" onClick={() => setNewName(null)}>
                Cancel
              </Button>
            </form>
          )}
          <p className="flex flex-wrap items-center gap-2 font-medium">
            {library.name}
            {newName === null && (
              <button
                type="button"
                className="text-muted-foreground hover:text-foreground"
                aria-label={`Rename ${library.name}`}
                title="Rename. The folder keeps its name."
                onClick={() => setNewName(library.name)}
              >
                <PencilIcon className="size-3.5" />
              </button>
            )}
            <Badge variant="outline">{KIND_LABEL[library.kind]}</Badge>
            {sameKind > 1 && library.isDefault && (
              <Badge variant="secondary" title="A request that names no library goes here">
                Default
              </Badge>
            )}
          </p>
          <p className="truncate text-xs text-muted-foreground">
            Folder {library.folder} · {library.titleCount} {library.titleCount === 1 ? 'title' : 'titles'}
          </p>
        </div>
        <div className="flex flex-wrap items-center gap-2">
          <select
            aria-label={`Files in ${library.name}`}
            className={`${selectClass} w-40`}
            value={library.retention}
            disabled={update.isPending || (!canJit && library.retention === 'keep')}
            onChange={(e) => {
              const retention = e.target.value as Retention
              const question = toJustInTime(library, retention)
              if (question === null || window.confirm(question)) update.mutate({ retention })
            }}
          >
            <option value="keep">Keep files</option>
            <option value="jit" disabled={!canJit}>
              Just-in-time
            </option>
          </select>
          <select
            aria-label={`Quality of ${library.name}`}
            className={`${selectClass} w-40`}
            value={library.qualityProfileId}
            disabled={update.isPending}
            onChange={(e) => update.mutate({ qualityProfileId: Number(e.target.value) })}
          >
            {profiles.map((profile) => (
              <option key={profile.id} value={profile.id}>
                {profile.name}
              </option>
            ))}
          </select>
          {sameKind > 1 && !library.isDefault && (
            <Button
              variant="outline"
              size="sm"
              disabled={makeDefault.isPending}
              title={`New ${KIND_LABEL[library.kind].toLowerCase()} go in this library unless another one is chosen`}
              onClick={() => makeDefault.mutate()}
            >
              {makeDefault.isPending ? <Loader2Icon className="animate-spin" /> : <StarIcon />} Make default
            </Button>
          )}
          <Button
            variant="outline"
            size="sm"
            aria-expanded={showPreferences}
            title="What this library prefers in a release, its indexers and its folders"
            onClick={() => setShowPreferences(!showPreferences)}
          >
            <ListOrderedIcon /> Preferences{preferenceCount > 0 ? ` (${preferenceCount})` : ''}
          </Button>
          <Button variant="outline" size="sm" disabled={scanning} title="Look for files that are already in the folder" onClick={() => startScan.mutate()}>
            {scanning ? <Loader2Icon className="animate-spin" /> : <FolderSearchIcon />} Find files
          </Button>
          {library.kind !== 'music' && (
            <Button
              variant="outline"
              size="sm"
              aria-expanded={showRename}
              title="Rename the folders and files of this library to the current naming, after a preview"
              onClick={() => setShowRename(!showRename)}
            >
              <PenLineIcon /> Rename files
            </Button>
          )}
          <Button
            variant="ghost"
            size="icon"
            aria-label={`Remove ${library.name}`}
            disabled={remove.isPending}
            title="Remove this library"
            onClick={() => {
              const titles = library.titleCount
              if (
                window.confirm(
                  titles === 0
                    ? `Remove the library ${library.name} from AlphaReign? Its folder stays on disk.`
                    : `Remove ${library.name} and its ${titles} ${titles === 1 ? 'title' : 'titles'} from AlphaReign? Their requests and history go too, and downloads that run are stopped. The files in the folder stay on disk.`,
                )
              ) {
                remove.mutate()
              }
            }}
          >
            {remove.isPending ? <Loader2Icon className="animate-spin" /> : <Trash2Icon />}
          </Button>
        </div>
      </div>
      {showPreferences && <LibraryPreferences library={library} advanced={advanced} />}
      {showRename && <RenamePanel scope="library" id={library.id} />}
      {last?.state === 'failed' && <p className="text-xs text-destructive">The last look through the folder failed: {last.error}</p>}
      {last?.state === 'done' && last.report && (
        <div className="text-xs text-muted-foreground">
          <p>
            Last look {formatRelative(last.finishedAt)}: {last.report.files} {library.kind === 'music' ? 'sound' : 'video'}{' '}
            {last.report.files === 1 ? 'file' : 'files'}, {last.report.added} added, {last.report.known} known already
            {last.report.unmatched.length > 0 && (
              <>
                , {last.report.unmatched.length} not recognised.{' '}
                <button type="button" className="underline" aria-expanded={showMisses} onClick={() => setShowMisses(!showMisses)}>
                  {showMisses ? 'Hide them' : 'Show them'}
                </button>
              </>
            )}
            {last.report.unmatched.length === 0 && '.'}
          </p>
          {showMisses && (
            <ul className="mt-2 grid gap-1">
              {last.report.unmatched
                .filter(([path]) => !assigned.includes(path))
                .map(([path, reason]) => (
                  <li key={path}>
                    <span className="font-mono">{path}</span>: {reason}{' '}
                    {assigning === path ? (
                      <AssignFile
                        library={library}
                        path={path}
                        onCancel={() => setAssigning(null)}
                        onDone={() => {
                          setAssigning(null)
                          setAssigned([...assigned, path])
                        }}
                      />
                    ) : (
                      <button type="button" className="underline" onClick={() => setAssigning(path)}>
                        Assign
                      </button>
                    )}
                  </li>
                ))}
            </ul>
          )}
        </div>
      )}
    </li>
  )
}

/** The types of library, with what each is for and the name a first one gets. */
const TYPES: { kind: LibraryKind; label: string; icon: typeof FilmIcon; about: string }[] = [
  { kind: 'movie', label: 'Movies', icon: FilmIcon, about: 'One file for each title.' },
  { kind: 'series', label: 'Series', icon: TvIcon, about: 'Seasons and episodes.' },
  { kind: 'anime', label: 'Anime', icon: SparklesIcon, about: 'Series with anime numbering, batches and AniDB.' },
  { kind: 'music', label: 'Music', icon: MusicIcon, about: 'Artists and albums. Files are always kept.' },
]

/** The name a new library of this type starts with: the type's name, with a number when that is taken. */
function freeName(label: string, taken: string[]): string {
  const used = taken.map((name) => name.toLowerCase())
  if (!used.includes(label.toLowerCase())) return label
  for (let n = 2; ; n++) if (!used.includes(`${label} ${n}`.toLowerCase())) return `${label} ${n}`
}

/** The folder AlphaReign would make for a name: letters, digits, spaces, - and _. */
function folderFor(name: string): string {
  return name
    .replace(/[^\p{L}\p{N} _-]/gu, ' ')
    .split(/\s+/)
    .filter(Boolean)
    .join(' ')
}

function NewLibraryForm({
  profiles: allProfiles,
  jitEnabled,
  advanced,
  existing,
}: {
  profiles: QualityProfile[]
  jitEnabled: boolean
  advanced: boolean
  existing: Library[]
}) {
  const profiles = advanced ? allProfiles : allProfiles.filter((p) => p.builtIn)
  const queryClient = useQueryClient()
  const id = useId()
  // Nothing is asked until a type is chosen; the type fills in the rest.
  const [kind, setKind] = useState<LibraryKind | null>(null)
  const [name, setName] = useState('')
  // The folder follows the name until the person types one.
  const [folder, setFolder] = useState<string | null>(null)
  const [retention, setRetention] = useState<Retention>('keep')
  // 1080p is the level most people want.
  const [profile, setProfile] = useState((allProfiles.find((p) => p.builtIn && p.name === '1080p') ?? allProfiles[0])?.id ?? 1)
  const [keepAhead, setKeepAhead] = useState('')
  const [seasonFolders, setSeasonFolders] = useState(true)
  const [bySeason, setBySeason] = useState(false)
  const [makeDefault, setMakeDefault] = useState(false)
  const [typeSettings, setTypeSettings] = useState<TypeSettings>(TYPE_SETTINGS_DEFAULT)

  function choose(next: LibraryKind) {
    const type = TYPES.find((t) => t.kind === next)
    setKind(next)
    setName(
      freeName(
        type?.label ?? '',
        existing.map((library) => library.name),
      ),
    )
    setFolder(null)
    setRetention('keep')
    setKeepAhead('')
    setSeasonFolders(true)
    setBySeason(false)
    setMakeDefault(false)
    setTypeSettings(TYPE_SETTINGS_DEFAULT)
  }

  const shownFolder = folder ?? folderFor(name)
  const create = useMutation({
    mutationFn: () => {
      const episodes = kind === 'series' || kind === 'anime'
      const jit = retention === 'jit'
      return api.createLibrary({
        name,
        kind: kind ?? 'movie',
        retention,
        qualityProfileId: profile,
        folder: folder ?? undefined,
        keepAhead: jit && episodes && keepAhead !== '' ? Number(keepAhead) : undefined,
        seasonFolders: episodes ? seasonFolders : undefined,
        bySeason: jit && episodes ? bySeason : undefined,
        makeDefault,
        typeSettings,
      })
    },
    onSuccess: ({ library }) => {
      toast.success(`Created ${library.name} in the folder ${library.folder}`)
      setKind(null)
      void queryClient.invalidateQueries({ queryKey: ['libraries'] })
      void queryClient.invalidateQueries({ queryKey: ['home'] })
    },
    onError: (error) => toast.error(error.message),
  })
  function submit(event: FormEvent) {
    event.preventDefault()
    create.mutate()
  }
  const canJit = jitEnabled && kind !== 'music'
  const episodes = kind === 'series' || kind === 'anime'
  const othersOfKind = existing.filter((library) => library.kind === kind)
  return (
    <form onSubmit={submit} className="grid gap-4 rounded-xl border border-dashed border-border/70 p-4">
      <div className="grid gap-2">
        <p className="text-sm font-medium">New library</p>
        <div role="group" aria-label="Type of library" className="grid gap-2 sm:grid-cols-2 lg:grid-cols-4">
          {TYPES.map((type) => (
            <button
              key={type.kind}
              type="button"
              aria-pressed={kind === type.kind}
              onClick={() => choose(type.kind)}
              className={cn(
                'flex items-start gap-3 rounded-lg border p-3 text-left outline-none transition focus-visible:ring-3 focus-visible:ring-ring/50',
                kind === type.kind ? 'border-primary bg-primary/10' : 'border-border/70 hover:bg-muted/50',
              )}
            >
              <type.icon className="mt-0.5 size-4 shrink-0" aria-hidden />
              <span className="min-w-0">
                <span className="block text-sm font-medium">{type.label}</span>
                <span className="block text-xs text-muted-foreground">{type.about}</span>
              </span>
            </button>
          ))}
        </div>
        {kind === null && <p className="text-xs text-muted-foreground">Choose a type. You can have several of one type, such as Movies and Kids Movies.</p>}
      </div>
      {kind !== null && (
        <>
          <div className="grid gap-3 sm:grid-cols-2">
            <div className="grid gap-1.5">
              <Label htmlFor={`${id}-name`}>Name</Label>
              <Input id={`${id}-name`} required maxLength={64} value={name} onChange={(e) => setName(e.target.value)} />
            </div>
            <div className="grid gap-1.5">
              <Label htmlFor={`${id}-folder`}>Folder in the media folder</Label>
              <Input
                id={`${id}-folder`}
                required
                maxLength={200}
                className="font-mono"
                value={shownFolder}
                onChange={(e) => setFolder(e.target.value)}
                aria-describedby={`${id}-folder-help`}
              />
            </div>
            <p id={`${id}-folder-help`} className="text-xs text-muted-foreground sm:col-span-2">
              The folder is made if it is not there. A folder that has files already is fine: use “Find files” afterwards. Folders inside folders are written
              with a slash, as in Kids/Movies.
            </p>
            <div className="grid gap-1.5">
              <Label htmlFor={`${id}-files`}>Files</Label>
              <select id={`${id}-files`} className={selectClass} value={retention} onChange={(e) => setRetention(e.target.value as Retention)}>
                <option value="keep">Keep files</option>
                <option value="jit" disabled={!canJit}>
                  Just-in-time: remove after watching
                </option>
              </select>
            </div>
            <div className="grid gap-1.5">
              <Label htmlFor={`${id}-quality`}>Quality</Label>
              <select id={`${id}-quality`} className={selectClass} value={profile} onChange={(e) => setProfile(Number(e.target.value))}>
                {profiles.map((p) => (
                  <option key={p.id} value={p.id}>
                    {p.name}
                  </option>
                ))}
              </select>
            </div>
          </div>
          {(episodes || othersOfKind.length > 0) && (
            <div className="grid gap-3">
              {episodes && (
                <label className="flex items-center justify-between gap-4 text-sm">
                  <span>
                    Season folders
                    <span className="block text-xs text-muted-foreground">Episodes go in “Season 01” folders inside the series folder.</span>
                  </span>
                  <Switch checked={seasonFolders} onCheckedChange={setSeasonFolders} />
                </label>
              )}
              {episodes && retention === 'jit' && (
                <>
                  <label className="flex items-center justify-between gap-4 text-sm">
                    <span>
                      A season at a time
                      <span className="block text-xs text-muted-foreground">
                        Fetch the season being watched whole and keep it until all of it is watched. Off keeps a few episodes ahead.
                      </span>
                    </span>
                    <Switch checked={bySeason} onCheckedChange={setBySeason} />
                  </label>
                  {!bySeason && (
                    <label className="flex items-center justify-between gap-4 text-sm">
                      <span>
                        Episodes to keep ahead
                        <span className="block text-xs text-muted-foreground">Empty takes the number set under Storage.</span>
                      </span>
                      <Input
                        type="number"
                        min={1}
                        max={50}
                        className="w-24"
                        placeholder="Storage"
                        value={keepAhead}
                        onChange={(e) => setKeepAhead(e.target.value)}
                      />
                    </label>
                  )}
                </>
              )}
              {othersOfKind.length > 0 && (
                <label className="flex items-center justify-between gap-4 text-sm">
                  <span>
                    Make this the default
                    <span className="block text-xs text-muted-foreground">
                      New requests of this type go here unless another library is chosen. Now that is{' '}
                      {(othersOfKind.find((library) => library.isDefault) ?? othersOfKind[0]).name}.
                    </span>
                  </span>
                  <Switch checked={makeDefault} onCheckedChange={setMakeDefault} />
                </label>
              )}
            </div>
          )}
          <div className="grid gap-4 rounded-lg border border-border/60 p-4">
            <p className="text-sm font-medium">{TYPE_SETTINGS_TITLE[kind]}</p>
            <TypeSettingsFields kind={kind} value={typeSettings} onChange={setTypeSettings} disabled={create.isPending} />
          </div>
          <div className="flex flex-wrap items-center gap-2">
            <Button type="submit" disabled={create.isPending}>
              {create.isPending ? <Loader2Icon className="animate-spin" /> : <PlusIcon />}
              Add library
            </Button>
            <Button type="button" variant="ghost" disabled={create.isPending} onClick={() => setKind(null)}>
              Cancel
            </Button>
            <p className="text-xs text-muted-foreground">Preferred releases, indexers, subtitles and conversion are set on the library after it is made.</p>
          </div>
        </>
      )}
    </form>
  )
}

export function LibrariesCard({ jitEnabled, advanced }: { jitEnabled: boolean; advanced: boolean }) {
  const libraries = useQuery({ queryKey: ['libraries'], queryFn: api.libraries })
  const profiles = useQuery({ queryKey: ['quality-profiles'], queryFn: api.qualityProfiles })
  const list = libraries.data?.libraries ?? []
  const profileList = profiles.data?.qualityProfiles ?? []
  return (
    <Card className="bg-card/60 backdrop-blur">
      <CardHeader>
        <CardTitle>Libraries</CardTitle>
        <CardDescription>
          Each library is a folder in the media folder, with a quality: Any, 4K, 1080p or 720p. You can have several of a kind, such as Movies and Kids Movies:
          a title is put in one when it is requested and can be moved later on its page. “Keep files” never deletes.{' '}
          {jitEnabled
            ? '“Just-in-time” removes a file after its requester has watched it.'
            : 'Turn on just-in-time under Storage to let a library remove watched files.'}
        </CardDescription>
      </CardHeader>
      <CardContent className="grid gap-4">
        {list.length > 0 && (
          <ul className="divide-y divide-border/60">
            {list.map((library) => (
              <LibraryRow
                key={library.id}
                library={library}
                profiles={profileList}
                jitEnabled={jitEnabled}
                advanced={advanced}
                sameKind={list.filter((other) => other.kind === library.kind).length}
              />
            ))}
          </ul>
        )}
        {libraries.isError && <p className="text-sm text-destructive">Could not load libraries: {libraries.error.message}</p>}
        {profileList.length > 0 && libraries.data && <NewLibraryForm profiles={profileList} jitEnabled={jitEnabled} advanced={advanced} existing={list} />}
      </CardContent>
    </Card>
  )
}
