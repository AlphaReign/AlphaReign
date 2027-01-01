import { BackupsCard } from '@/components/backups-card'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { CopyIcon, KeyRoundIcon, Loader2Icon, SlidersHorizontalIcon } from 'lucide-react'
import { useId, useState } from 'react'
import { useSearchParams } from 'react-router-dom'
import { toast } from 'sonner'
import { IndexersCard, UsenetServersCard, TrackersCard } from '@/components/connections'
import { FormatsCard, NameTesterCard } from '@/components/formats-card'
import { NotificationsCard } from '@/components/notifications-card'
import { UsersCard } from '@/components/users-card'
import { LibraryOrderCard } from '@/components/library-order-card'
import { ConversionProfilesCard } from '@/components/conversion-profiles-card'
import { PreviewsCard } from '@/components/previews-card'
import { FileRulesCard } from '@/components/file-rules'
import { ProfilesCard } from '@/components/profiles-card'
import { LibrariesCard } from '@/components/libraries-card'
import { MediaServersCard } from '@/components/media-servers-card'
import { ImportAppsCard } from '@/components/import-card'
import { TakeoverCard } from '@/components/takeover-card'
import { TakeoverListCard } from '@/components/takeover-list-card'
import { PageHeader } from '@/components/page'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Skeleton } from '@/components/ui/skeleton'
import { Switch } from '@/components/ui/switch'
import { Credits } from '@/components/credits'
import { TmdbTest } from '@/components/tmdb-test'
import { api, type Setting, type SettingValue, type User } from '@/lib/api'
import { useAdvanced } from '@/hooks/use-advanced'

const GROUP_HELP: Record<string, string> = {
  General: 'How this AlphaReign shows itself.',
  Security: 'Sign-in and access.',
  'Just-in-time': 'Keep only what is about to be watched. With the switch off, AlphaReign keeps every file.',
  Requests: 'Limits for household users.',
  Metadata: 'Where titles, posters and descriptions come from.',
  Storage: 'Disk space rules.',
  Downloads: 'For Usenet and torrents alike.',
  'Night search': 'What is missing and what could be better is looked for once a night.',
  Torrents: 'How AlphaReign downloads and seeds torrents.',
  'Torrent sites': 'For the torrent sites AlphaReign searches with a definition.',
  Music: 'For music libraries.',
  Subtitles: 'Subtitles from OpenSubtitles.com, with your own key and account.',
  AniDB: 'AniDB knows anime files by their content: which anime, episode and release group a file is.',
  System: 'Housekeeping.',
}

function useSaveSetting() {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: ({ key, value }: { key: string; value: SettingValue }) => api.updateSetting(key, value),
    onSuccess: (data) => {
      queryClient.setQueryData(['settings'], data)
      for (const queryKey of [['me'], ['setup'], ['home'], ['watch-home']]) {
        void queryClient.invalidateQueries({ queryKey })
      }
      toast.success('Saved')
    },
    onError: (error) => toast.error(error.message),
  })
}

function BoolRow({ setting }: { setting: Setting }) {
  const save = useSaveSetting()
  const id = useId()
  return (
    <div className="flex items-start justify-between gap-6">
      <div className="grid gap-1">
        <Label htmlFor={id}>{setting.label}</Label>
        <p className="text-sm text-muted-foreground">{setting.help}</p>
      </div>
      <Switch
        id={id}
        checked={setting.value === true}
        disabled={save.isPending}
        onCheckedChange={(checked) => save.mutate({ key: setting.key, value: checked })}
      />
    </div>
  )
}

function ValueRow({ setting }: { setting: Setting }) {
  const save = useSaveSetting()
  const id = useId()
  const [draft, setDraft] = useState(String(setting.value))
  const isInt = setting.kind === 'int'
  const changed = draft !== String(setting.value)

  // A value the server refuses is not left in the field as if it were saved.
  const revert = () => setDraft(String(setting.value))
  function commit() {
    if (!changed) return
    if (isInt) {
      const n = Number(draft)
      if (!Number.isInteger(n)) {
        toast.error(`${setting.label} must be a whole number.`)
        return
      }
      save.mutate({ key: setting.key, value: n }, { onError: revert })
    } else {
      save.mutate({ key: setting.key, value: draft }, { onError: revert })
    }
  }

  return (
    <div className="grid gap-2 sm:grid-cols-[1fr_12rem] sm:items-start sm:gap-6">
      <div className="grid gap-1">
        <Label htmlFor={id}>{setting.label}</Label>
        <p className="text-sm text-muted-foreground">
          {setting.help}
          {isInt && setting.min !== null && setting.max !== null && ` ${setting.min} to ${setting.max}.`}
        </p>
      </div>
      <form
        className="flex gap-2"
        onSubmit={(event) => {
          event.preventDefault()
          commit()
        }}
      >
        <Input
          id={id}
          type={isInt ? 'number' : 'text'}
          inputMode={isInt ? 'numeric' : undefined}
          min={setting.min ?? undefined}
          max={isInt ? (setting.max ?? undefined) : undefined}
          maxLength={!isInt ? (setting.max ?? undefined) : undefined}
          value={draft}
          onChange={(e) => setDraft(e.target.value)}
          onBlur={commit}
          className="tabular-nums"
        />
        {save.isPending && <Loader2Icon className="mt-2 size-4 shrink-0 animate-spin text-muted-foreground" />}
      </form>
    </div>
  )
}

function ApiKeyRow({ setting }: { setting: Setting }) {
  const queryClient = useQueryClient()
  const [shown, setShown] = useState<string | null>(null)
  const regenerate = useMutation({
    mutationFn: api.regenerateApiKey,
    onSuccess: (data) => {
      setShown(data.apiKey)
      void queryClient.invalidateQueries({ queryKey: ['settings'] })
    },
    onError: (error) => toast.error(error.message),
  })
  const hasKey = setting.value !== ''
  return (
    <div className="grid gap-3">
      <div className="flex flex-wrap items-start justify-between gap-4">
        <div className="grid gap-1">
          <Label>{setting.label}</Label>
          <p className="text-sm text-muted-foreground">
            {setting.help} {hasKey ? 'A key is set.' : 'No key is set, so the header is refused.'}
          </p>
        </div>
        <Button variant="outline" disabled={regenerate.isPending} onClick={() => regenerate.mutate()}>
          {regenerate.isPending ? <Loader2Icon className="animate-spin" /> : <KeyRoundIcon />}
          {hasKey ? 'Replace key' : 'Create key'}
        </Button>
      </div>
      {shown && (
        <div className="rounded-lg border border-primary/30 bg-primary/5 p-3">
          <p className="mb-2 text-sm">Copy this key now. It is not shown again.</p>
          <div className="flex gap-2">
            <Input readOnly value={shown} className="font-mono text-xs" onFocus={(e) => e.target.select()} />
            <Button
              variant="secondary"
              size="icon"
              aria-label="Copy the API key"
              onClick={() => {
                void navigator.clipboard.writeText(shown).then(
                  () => toast.success('Copied'),
                  () => toast.error('Could not copy. Select the key and copy it by hand.'),
                )
              }}
            >
              <CopyIcon />
            </Button>
          </div>
        </div>
      )}
    </div>
  )
}

/** A secret other than the API key: typed in, saved, and never shown again. */
function SecretRow({ setting }: { setting: Setting }) {
  const save = useSaveSetting()
  const id = useId()
  const [draft, setDraft] = useState('')
  const isSet = setting.value !== ''
  return (
    <div className="grid gap-2 sm:grid-cols-[1fr_20rem] sm:items-start sm:gap-6">
      <div className="grid gap-1">
        <Label htmlFor={id}>{setting.label}</Label>
        <p className="text-sm text-muted-foreground">
          {setting.help} {isSet ? 'A value is saved.' : 'Nothing is saved yet.'}
        </p>
      </div>
      <form
        className="flex gap-2"
        onSubmit={(event) => {
          event.preventDefault()
          save.mutate({ key: setting.key, value: draft.trim() }, { onSuccess: () => setDraft('') })
        }}
      >
        <Input
          id={id}
          type="password"
          autoComplete="off"
          placeholder={isSet ? 'Replace the saved value' : 'Paste the value'}
          value={draft}
          onChange={(e) => setDraft(e.target.value)}
        />
        <Button type="submit" variant="outline" disabled={save.isPending || draft.trim() === ''}>
          {save.isPending && <Loader2Icon className="animate-spin" />}
          Save
        </Button>
      </form>
    </div>
  )
}

/** Sign in to AniDB with what is saved. AniDB wants few sign-ins, so this is a button and not done on every change. */
function AniDbTest() {
  const test = useMutation({
    mutationFn: api.testAniDb,
    onSuccess: ({ message }) => toast.success(message),
    onError: (error) => toast.error(error.message),
  })
  return (
    <Button variant="outline" className="w-fit" disabled={test.isPending} onClick={() => test.mutate()}>
      {test.isPending && <Loader2Icon className="animate-spin" />} Test the AniDB sign-in
    </Button>
  )
}

/** Try the OpenSubtitles key and sign-in that are saved. */
function SubtitlesTest() {
  const test = useMutation({
    mutationFn: api.testSubtitles,
    onSuccess: ({ message }) => toast.success(message),
    onError: (error) => toast.error(error.message),
  })
  return (
    <Button variant="outline" className="w-fit" disabled={test.isPending} onClick={() => test.mutate()}>
      {test.isPending && <Loader2Icon className="animate-spin" />} Test the OpenSubtitles key
    </Button>
  )
}

type Tab = 'general' | 'libraries' | 'quality' | 'storage' | 'downloads' | 'subtitles' | 'streaming' | 'anime' | 'connections' | 'import' | 'users'

const TABS: { value: Tab; label: string }[] = [
  { value: 'general', label: 'General' },
  { value: 'libraries', label: 'Libraries' },
  { value: 'quality', label: 'Quality' },
  { value: 'storage', label: 'Storage' },
  { value: 'downloads', label: 'Downloads' },
  { value: 'subtitles', label: 'Subtitles' },
  { value: 'streaming', label: 'Streaming' },
  { value: 'anime', label: 'Anime' },
  { value: 'connections', label: 'Connections' },
  { value: 'import', label: 'Import' },
  { value: 'users', label: 'Users' },
]

/** The tab each group of plain settings is shown on. A group not named here is shown on General. */
const GROUP_TAB: Record<string, Tab> = {
  'Just-in-time': 'storage',
  Storage: 'storage',
  Downloads: 'downloads',
  'Night search': 'downloads',
  Torrents: 'downloads',
  'Torrent sites': 'connections',
  Music: 'libraries',
  Quality: 'quality',
  Subtitles: 'subtitles',
  Streaming: 'streaming',
  AniDB: 'anime',
  Requests: 'users',
}

/** A setting that was given where AlphaReign was started. It is shown, with the variable that sets it, and cannot be changed here. */
function FixedRow({ setting }: { setting: Setting }) {
  const value = setting.kind === 'bool' ? (setting.value ? 'On' : 'Off') : setting.kind === 'secret' ? 'Set' : String(setting.value)
  return (
    <div className="grid gap-1.5">
      <p className="text-sm font-medium">{setting.label}</p>
      <p className="font-mono text-sm">{value === '' ? '(empty)' : value}</p>
      <p className="text-xs text-muted-foreground">
        {setting.help} Set where AlphaReign was started, by <span className="font-mono">{setting.fixedBy}</span>, its flag or alphareign.yaml; change it there.
      </p>
    </div>
  )
}

/**
 * The top folder for media. When AlphaReign was started with the folder given on the command line or
 * in its environment, that wins, and the field says so and cannot be changed here.
 */
function MediaFolderRow({ setting }: { setting: Setting }) {
  const status = useQuery({ queryKey: ['system-status'], queryFn: api.systemStatus, staleTime: 30_000 })
  if (status.data?.mediaDirFixed) {
    return (
      <div className="grid gap-1.5">
        <p className="text-sm font-medium">{setting.label}</p>
        <p className="font-mono text-sm">{status.data.mediaDir}</p>
        <p className="text-xs text-muted-foreground">
          This folder was given when AlphaReign was started (<span className="font-mono">--media-dir</span> or <span className="font-mono">AR_MEDIA_DIR</span>),
          and that goes before a setting. To change it here, start AlphaReign without it.
        </p>
      </div>
    )
  }
  return (
    <div className="grid gap-1.5">
      <ValueRow setting={setting} />
      {status.data && <p className="text-xs text-muted-foreground">In use now: {status.data.mediaDir}</p>}
    </div>
  )
}

/** Groups that have a set place on their tab, in that order. The others follow in the order the server gives. */
const GROUP_ORDER = ['Downloads', 'Torrents']
const groupRank = (group: string) => (GROUP_ORDER.includes(group) ? GROUP_ORDER.indexOf(group) : GROUP_ORDER.length)

export function SettingsPage({ user }: { user: User }) {
  const settings = useQuery({ queryKey: ['settings'], queryFn: api.settings })
  // The tab is kept in the address, so a refresh or a shared link opens the same one.
  const [params, setParams] = useSearchParams()
  const tab = TABS.find((option) => option.value === params.get('tab'))?.value ?? 'general'
  const setTab = (value: Tab) => setParams(value === 'general' ? {} : { tab: value }, { replace: true })
  const [advanced, toggleAdvanced] = useAdvanced()
  const groups = new Map<string, Setting[]>()
  // Lists with their own card are not shown again as a plain field.
  const ownCard = new Set(['torrents.trackers'])
  // The settings most people never change show only when asked for.
  for (const setting of (settings.data?.settings ?? []).filter((s) => !ownCard.has(s.key) && (advanced || !s.advanced))) {
    groups.set(setting.group, [...(groups.get(setting.group) ?? []), setting])
  }
  const jitEnabled = settings.data?.settings.some((s) => s.key === 'jit.enabled' && s.value === true) ?? false
  return (
    <>
      <PageHeader title="Settings" description="Changes are saved as you make them." />
      <div className="mb-6 flex flex-wrap items-center justify-between gap-3">
        <div role="tablist" aria-label="Settings sections" className="inline-flex flex-wrap gap-1 rounded-xl bg-muted/60 p-1">
          {TABS.map((option) => (
            <Button
              key={option.value}
              role="tab"
              aria-selected={tab === option.value}
              size="sm"
              variant={tab === option.value ? 'default' : 'ghost'}
              onClick={() => setTab(option.value)}
            >
              {option.label}
            </Button>
          ))}
        </div>
        <Button variant="outline" size="sm" aria-pressed={advanced} onClick={toggleAdvanced}>
          <SlidersHorizontalIcon /> {advanced ? 'Hide advanced' : 'Show advanced'}
        </Button>
      </div>
      {settings.isPending && <Skeleton className="h-64 w-full" />}
      {settings.isError && <p className="text-sm text-destructive">Could not load settings: {settings.error.message}</p>}
      <div className="grid gap-6">
        {settings.data && tab === 'libraries' && <LibrariesCard jitEnabled={jitEnabled} advanced={advanced} />}
        {settings.data && tab === 'libraries' && <LibraryOrderCard />}
        {settings.data && tab === 'quality' && (
          <>
            {advanced ? (
              <>
                <ProfilesCard />
                <FormatsCard />
                <NameTesterCard />
              </>
            ) : (
              <p className="text-sm text-muted-foreground">
                Each library has a quality, chosen under Libraries. A quality prefers its own resolution and takes the next one down when that is all there is.
                Press “Show advanced” to change the qualities, and to set custom formats, scores and size limits yourself.
              </p>
            )}
            <ConversionProfilesCard />
            <PreviewsCard />
            <FileRulesCard />
          </>
        )}
        {settings.data && tab === 'connections' && (
          <>
            <IndexersCard />
            <UsenetServersCard />
            <MediaServersCard user={user} />
            <NotificationsCard />
          </>
        )}
        {tab === 'import' && (
          <>
            <TakeoverCard />
            <TakeoverListCard />
            <ImportAppsCard />
          </>
        )}
        {tab === 'users' && <UsersCard me={user} />}
        {[...groups.entries()]
          .filter(([group]) => (GROUP_TAB[group] ?? 'general') === tab)
          .sort(([a], [b]) => groupRank(a) - groupRank(b))
          .map(([group, items]) => (
            <Card key={group} className="bg-card/60 backdrop-blur">
              <CardHeader>
                <CardTitle>{group}</CardTitle>
                {GROUP_HELP[group] && <CardDescription>{GROUP_HELP[group]}</CardDescription>}
              </CardHeader>
              <CardContent className="grid gap-6">
                {items.map((setting) =>
                  setting.fixedBy ? (
                    <FixedRow key={setting.key} setting={setting} />
                  ) : setting.kind === 'bool' ? (
                    <BoolRow key={setting.key} setting={setting} />
                  ) : setting.key === 'general.api_key' ? (
                    <ApiKeyRow key={setting.key} setting={setting} />
                  ) : setting.key === 'storage.media_dir' ? (
                    <MediaFolderRow key={`${setting.key}:${String(setting.value)}`} setting={setting} />
                  ) : setting.kind === 'secret' ? (
                    <SecretRow key={setting.key} setting={setting} />
                  ) : (
                    // The key includes the value so the field resets when the stored value changes.
                    <ValueRow key={`${setting.key}:${String(setting.value)}`} setting={setting} />
                  ),
                )}
                {group === 'Metadata' && <TmdbTest />}
                {group === 'Metadata' && <Credits />}
                {group === 'Subtitles' && <SubtitlesTest />}
                {group === 'AniDB' && <AniDbTest />}
              </CardContent>
            </Card>
          ))}
        {settings.data && tab === 'downloads' && <TrackersCard />}
        {tab === 'storage' && <BackupsCard />}
      </div>
    </>
  )
}
