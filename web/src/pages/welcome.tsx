import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import {
  ArrowLeftIcon,
  ArrowRightIcon,
  CornerLeftUpIcon,
  FolderIcon,
  FolderOpenIcon,
  Loader2Icon,
  MagnetIcon,
  NewspaperIcon,
  PartyPopperIcon,
} from 'lucide-react'
import { useId, useState, type ReactNode } from 'react'
import { useNavigate } from 'react-router-dom'
import { toast } from 'sonner'
import { IndexersCard, TrackersCard, UsenetServersCard } from '@/components/connections'
import { TmdbTest } from '@/components/tmdb-test'
import { WizardFrame } from '@/components/wizard-frame'
import { MediaServersCard } from '@/components/media-servers-card'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Switch } from '@/components/ui/switch'
import { ImportAppsCard } from '@/components/import-card'
import { api, type User } from '@/lib/api'
import { WIZARD_STEPS } from '@/lib/wizard-steps'
import { formatBytes } from '@/lib/format'

const STEPS = WIZARD_STEPS.slice(1)

/** Choose a folder on the machine AlphaReign runs on. The browser cannot see that disk, so AlphaReign lists it. */
function FolderPicker({ value, onChange }: { value: string; onChange: (path: string) => void }) {
  const [browsing, setBrowsing] = useState(value)
  const inputId = useId()
  const list = useQuery({ queryKey: ['folders', browsing], queryFn: () => api.folders(browsing), retry: false })
  const go = (path: string) => {
    setBrowsing(path)
    onChange(path)
  }
  return (
    <div className="grid min-w-0 gap-3">
      <div className="grid min-w-0 gap-1.5">
        <Label htmlFor={inputId}>Folder</Label>
        <div className="flex min-w-0 gap-2">
          <Input id={inputId} className="min-w-0" value={value} placeholder="/srv/media" onChange={(e) => onChange(e.target.value)} />
          <Button type="button" variant="outline" onClick={() => setBrowsing(value)}>
            <FolderOpenIcon /> Open
          </Button>
        </div>
        <p className="text-xs text-muted-foreground">Type a path, or pick a folder below. A folder that does not exist yet is made for you.</p>
      </div>
      <div className="min-w-0 rounded-xl border border-border/60">
        <div className="flex items-center justify-between gap-2 border-b border-border/60 px-3 py-2 text-xs text-muted-foreground">
          <span className="min-w-0 truncate font-mono">{list.data?.path ?? browsing}</span>
          {list.data?.freeBytes != null && <span className="shrink-0">{formatBytes(list.data.freeBytes)} free</span>}
        </div>
        <ul className="max-h-56 overflow-y-auto p-1 text-sm">
          {list.data?.parent && (
            <li>
              <button
                type="button"
                className="flex w-full items-center gap-2 rounded-lg px-2 py-1.5 text-left hover:bg-muted"
                onClick={() => go(list.data.parent!)}
              >
                <CornerLeftUpIcon className="size-4 text-muted-foreground" /> Up one folder
              </button>
            </li>
          )}
          {list.data?.folders.map((folder) => (
            <li key={folder.path}>
              <button type="button" className="flex w-full items-center gap-2 rounded-lg px-2 py-1.5 text-left hover:bg-muted" onClick={() => go(folder.path)}>
                <FolderIcon className="size-4 text-primary" /> {folder.name}
              </button>
            </li>
          ))}
          {list.isPending && <li className="px-2 py-1.5 text-muted-foreground">Loading…</li>}
          {list.isError && <li className="px-2 py-1.5 text-muted-foreground">{list.error.message} It can still be chosen if AlphaReign is able to make it.</li>}
          {list.data && list.data.exists === false && (
            <li className="px-2 py-1.5 text-muted-foreground">
              The folder you typed is not there yet; AlphaReign makes it when you go on. This is the folder above it.
            </li>
          )}
          {list.data && list.data.folders.length === 0 && <li className="px-2 py-1.5 text-muted-foreground">No folders inside this one.</li>}
        </ul>
      </div>
    </div>
  )
}

function Choice({
  icon,
  title,
  children,
  checked,
  disabled,
  onChange,
}: {
  icon: ReactNode
  title: string
  children: ReactNode
  checked: boolean
  disabled?: boolean
  onChange?: (checked: boolean) => void
}) {
  const id = useId()
  return (
    <div className={`flex items-start gap-4 rounded-xl border border-border/60 p-4 ${disabled ? 'opacity-60' : ''}`}>
      <span className="grid size-10 shrink-0 place-items-center rounded-xl bg-primary/15 text-primary">{icon}</span>
      <div className="min-w-0 flex-1">
        <Label htmlFor={id} className="text-base">
          {title}
        </Label>
        <p className="mt-1 text-sm text-muted-foreground">{children}</p>
      </div>
      <Switch id={id} checked={checked} disabled={disabled} onCheckedChange={onChange} />
    </div>
  )
}

const LEVELS = [
  { name: 'Any', help: 'Whatever there is. A good 1080p copy is taken first.' },
  { name: '4K', help: '2160p when it exists, else 1080p. Files are large.' },
  { name: '1080p', help: 'Full HD, else 720p. Right for most screens.' },
  { name: '720p', help: 'Small files, for slow lines and small disks.' },
]

export function WelcomePage({ user }: { user: User }) {
  const navigate = useNavigate()
  const queryClient = useQueryClient()
  const [step, setStep] = useState(0)
  const status = useQuery({ queryKey: ['system-status'], queryFn: api.systemStatus })
  const libraries = useQuery({ queryKey: ['libraries'], queryFn: api.libraries })
  const profiles = useQuery({ queryKey: ['quality-profiles'], queryFn: api.qualityProfiles })
  const settings = useQuery({ queryKey: ['settings'], queryFn: api.settings })

  const [folder, setFolder] = useState<string | null>(null)
  const [usenet, setUsenet] = useState(true)
  const [torrents, setTorrents] = useState(false)
  const [level, setLevel] = useState('1080p')
  const [jit, setJit] = useState(false)
  const [tmdbKey, setTmdbKey] = useState('')
  const tmdbId = useId()

  const mediaFixed = status.data?.mediaDirFixed ?? false
  const currentFolder = folder ?? status.data?.mediaDir ?? ''
  const hasTmdbKey = settings.data?.settings.some((s) => s.key === 'metadata.tmdb_api_key' && s.value !== '') ?? false
  const existing = libraries.data?.libraries ?? []

  const refresh = () => {
    for (const queryKey of [['settings'], ['system-status'], ['libraries'], ['home']]) void queryClient.invalidateQueries({ queryKey })
  }
  // Each step that changes something saves it when the person goes on.
  const save = useMutation({
    mutationFn: async () => {
      if (step === 0 && !mediaFixed && currentFolder !== status.data?.mediaDir) {
        await api.updateSetting('storage.media_dir', currentFolder)
      }
      if (step === 5) {
        await api.updateSetting('jit.enabled', jit)
        const profile = profiles.data?.qualityProfiles.find((p) => p.builtIn && p.name === level)
        if (profile) {
          const retention = jit ? 'jit' : 'keep'
          for (const library of existing) {
            await api.updateLibrary(library.id, { qualityProfileId: profile.id, retention, keepAhead: library.keepAhead })
          }
          if (!existing.some((l) => l.kind === 'movie')) await api.createLibrary({ name: 'Movies', kind: 'movie', retention, qualityProfileId: profile.id })
          if (!existing.some((l) => l.kind === 'series')) await api.createLibrary({ name: 'Series', kind: 'series', retention, qualityProfileId: profile.id })
        }
      }
      if (step === 6 && tmdbKey.trim()) {
        // A key TMDB refuses is not saved: the step would look done and search would not work.
        await api.testTmdb(tmdbKey.trim())
        await api.updateSetting('metadata.tmdb_api_key', tmdbKey.trim())
      }
      if (step === STEPS.length - 1) {
        await api.updateSetting('general.onboarding_done', true)
      }
    },
    onSuccess: () => {
      refresh()
      if (step === STEPS.length - 1) {
        navigate('/discover')
        return
      }
      // Indexers are needed for either way of downloading; Usenet servers only for Usenet.
      const next = step + 1
      setStep(next === 2 && !usenet && !torrents ? 4 : next === 3 && !usenet ? 4 : next)
    },
    onError: (error) => toast.error(error.message),
  })
  const back = () => setStep(step === 4 && !usenet ? (torrents ? 2 : 1) : step - 1)

  return (
    <div className="ar-backdrop min-h-svh px-4 py-10">
      <WizardFrame step={step + 1}>
        {step === 0 && (
          <Card className="bg-card/60 backdrop-blur">
            <CardHeader>
              <CardTitle>Where does your media live?</CardTitle>
              <CardDescription>
                Choose one folder. AlphaReign makes a folder in it for each library (Movies, Series) and one for downloads. You can watch right in AlphaReign,
                or point Plex or Jellyfin at the library folders.
              </CardDescription>
            </CardHeader>
            <CardContent className="min-w-0">
              {mediaFixed ? (
                <p className="text-sm">
                  The media folder was given when AlphaReign was started: <span className="font-mono">{status.data?.mediaDir}</span>
                </p>
              ) : (
                status.data && <FolderPicker value={currentFolder} onChange={setFolder} />
              )}
            </CardContent>
          </Card>
        )}

        {step === 1 && (
          <Card className="bg-card/60 backdrop-blur">
            <CardHeader>
              <CardTitle>How do you download?</CardTitle>
              <CardDescription>AlphaReign downloads by itself; you do not need another download program.</CardDescription>
            </CardHeader>
            <CardContent className="grid gap-3">
              <Choice icon={<NewspaperIcon className="size-5" />} title="Usenet" checked={usenet} onChange={setUsenet}>
                You have an account with a Usenet provider and at least one indexer that finds releases.
              </Choice>
              <Choice icon={<MagnetIcon className="size-5" />} title="Torrents" checked={torrents} onChange={setTorrents}>
                You have a Torznab address for torrent search, for example from Prowlarr or Jackett. AlphaReign seeds what it downloads for a time, then removes
                its download copy.
              </Choice>
            </CardContent>
          </Card>
        )}

        {step === 2 && (
          <>
            <IndexersCard />
            {torrents && <TrackersCard />}
          </>
        )}
        {step === 3 && <UsenetServersCard />}
        {step === 4 && <MediaServersCard user={user} />}

        {step === 5 && (
          <Card className="bg-card/60 backdrop-blur">
            <CardHeader>
              <CardTitle>Which quality do you want?</CardTitle>
              <CardDescription>
                {existing.length > 0
                  ? 'This is set on the libraries you have. A library can have its own quality later.'
                  : 'AlphaReign makes a Movies and a Series library with this quality. A library can have its own quality later.'}
              </CardDescription>
            </CardHeader>
            <CardContent className="grid gap-4">
              <div role="radiogroup" aria-label="Quality" className="grid gap-3 sm:grid-cols-2">
                {LEVELS.map((option) => (
                  <button
                    key={option.name}
                    type="button"
                    role="radio"
                    aria-checked={level === option.name}
                    onClick={() => setLevel(option.name)}
                    className={`rounded-xl border p-4 text-left transition ${level === option.name ? 'border-primary bg-primary/10' : 'border-border/60 hover:bg-muted/50'}`}
                  >
                    <span className="text-base font-medium">{option.name}</span>
                    <span className="mt-1 block text-sm text-muted-foreground">{option.help}</span>
                  </button>
                ))}
              </div>
              <Choice icon={<PartyPopperIcon className="size-5" />} title="Delete a file after it was watched" checked={jit} onChange={setJit}>
                Just-in-time: AlphaReign downloads what you ask for, keeps the next episodes ready, and removes each file a day after you watched it. The title
                stays in your library. Leave this off to keep every file, as Sonarr and Radarr do. You can turn it on later in Settings.
              </Choice>
            </CardContent>
          </Card>
        )}

        {step === 6 && (
          <Card className="bg-card/60 backdrop-blur">
            <CardHeader>
              <CardTitle>Titles and pictures</CardTitle>
              <CardDescription>
                AlphaReign reads names, episodes and posters from The Movie Database (TMDB). It needs a free API key from your TMDB account: themoviedb.org,
                Settings, API.
              </CardDescription>
            </CardHeader>
            <CardContent className="grid gap-1.5">
              <Label htmlFor={tmdbId}>TMDB API key</Label>
              <Input
                id={tmdbId}
                type="password"
                autoComplete="off"
                value={tmdbKey}
                placeholder={hasTmdbKey ? 'A key is saved. Leave empty to keep it.' : ''}
                onChange={(e) => {
                  setTmdbKey(e.target.value)
                  // The refusal was about the key as it was; it goes once the key is changed.
                  save.reset()
                }}
              />
              {!hasTmdbKey && !tmdbKey.trim() && (
                <p className="text-xs text-amber-600 dark:text-amber-400">Without a key AlphaReign cannot search for titles.</p>
              )}
              {(hasTmdbKey || tmdbKey.trim()) && <TmdbTest apiKey={tmdbKey.trim()} />}
              {save.isError && (
                <p role="alert" className="text-sm text-destructive">
                  {save.error.message} The key was not saved. Correct it, or empty the field to go on without one.
                </p>
              )}
            </CardContent>
          </Card>
        )}

        {step === 7 && (
          <>
            <Card className="bg-card/60 backdrop-blur">
              <CardHeader>
                <CardTitle>Bring in what you have</CardTitle>
                <CardDescription>
                  If Sonarr, Radarr or Shoko already keep your titles, import them here. You can skip this and do it later under Settings, Import.
                </CardDescription>
              </CardHeader>
            </Card>
            <ImportAppsCard />
          </>
        )}

        {step === 8 && (
          <Card className="bg-card/60 backdrop-blur">
            <CardHeader>
              <CardTitle>AlphaReign is ready</CardTitle>
              <CardDescription>Search for a movie or a series and request it. Activity shows what AlphaReign is doing.</CardDescription>
            </CardHeader>
            <CardContent className="grid gap-2 text-sm">
              <p>
                Media folder: <span className="font-mono">{status.data?.mediaDir}</span>
              </p>
              <p>
                Watch directly in AlphaReign, or in Plex or Jellyfin by adding a library for each of these folders:{' '}
                {existing.map((l) => l.folder).join(', ') || 'none yet'}. Do not add the downloads folder.
              </p>
            </CardContent>
          </Card>
        )}

        <footer className="flex flex-wrap items-center justify-between gap-2">
          <Button variant="ghost" disabled={step === 0 || save.isPending} onClick={back}>
            <ArrowLeftIcon /> Back
          </Button>
          <div className="flex gap-2">
            {step < STEPS.length - 1 && (
              <Button variant="ghost" onClick={() => navigate('/')}>
                Finish later
              </Button>
            )}
            <Button disabled={save.isPending} onClick={() => save.mutate()}>
              {save.isPending && <Loader2Icon className="animate-spin" />}
              {step === STEPS.length - 1 ? 'Start using AlphaReign' : 'Continue'}
              {step < STEPS.length - 1 && <ArrowRightIcon />}
            </Button>
          </div>
        </footer>
      </WizardFrame>
    </div>
  )
}
