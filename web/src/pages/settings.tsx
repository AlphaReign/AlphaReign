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
import { TakeoverDoneCard } from '@/components/takeover-done-card'
import { TakeoverGoCard } from '@/components/takeover-go-card'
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
import { selectClass } from '@/lib/styles'
import { api, type Setting, type SettingAction, type SettingValue, type User } from '@/lib/api'
import { useAdvanced } from '@/hooks/use-advanced'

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
        {setting.note && <p className="text-xs text-muted-foreground">{setting.note}</p>}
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
          {setting.action?.label ?? 'Replace key'}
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

/** Tries what is saved in a group. A button, and not done on every change: AniDB wants few sign-ins. */
function SavedTest({ action }: { action: SettingAction }) {
  const test = useMutation({
    mutationFn: () => api.settingAction(action),
    onSuccess: ({ message }) => toast.success(message),
    onError: (error) => toast.error(error.message),
  })
  return (
    <Button variant="outline" className="w-fit" disabled={test.isPending} onClick={() => test.mutate()}>
      {test.isPending && <Loader2Icon className="animate-spin" />} {action.label}
    </Button>
  )
}

/** One of a few values. */
function ChoiceRow({ setting, choices }: { setting: Setting; choices: { value: string; label: string }[] }) {
  const save = useSaveSetting()
  const id = useId()
  const value = String(setting.value)
  return (
    <div className="grid gap-2 sm:grid-cols-[1fr_12rem] sm:items-start sm:gap-6">
      <div className="grid gap-1">
        <Label htmlFor={id}>{setting.label}</Label>
        <p className="text-sm text-muted-foreground">{setting.help}</p>
      </div>
      <select
        id={id}
        className={`${selectClass} w-full`}
        value={value}
        disabled={save.isPending}
        onChange={(e) => save.mutate({ key: setting.key, value: e.target.value })}
      >
        {!choices.some((choice) => choice.value === value) && <option value={value}>{value}</option>}
        {choices.map((choice) => (
          <option key={choice.value} value={choice.value}>
            {choice.label}
          </option>
        ))}
      </select>
    </div>
  )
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

export function SettingsPage({ user }: { user: User }) {
  const settings = useQuery({ queryKey: ['settings'], queryFn: api.settings })
  // The tab is kept in the address, so a refresh or a shared link opens the same one.
  const [params, setParams] = useSearchParams()
  const sections = settings.data?.sections ?? []
  const section = sections.find((option) => option.id === params.get('tab')) ?? sections[0]
  const tab = section?.id ?? 'general'
  const setTab = (value: string) => setParams(value === 'general' ? {} : { tab: value }, { replace: true })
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
          {sections.map((option) => (
            <Button
              key={option.id}
              role="tab"
              aria-selected={tab === option.id}
              size="sm"
              variant={tab === option.id ? 'default' : 'ghost'}
              onClick={() => setTab(option.id)}
            >
              {option.name}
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
            <TakeoverGoCard />
            <TakeoverDoneCard />
            <ImportAppsCard />
          </>
        )}
        {tab === 'users' && <UsersCard me={user} />}
        {(section?.groups ?? [])
          .map((group) => ({ group, items: groups.get(group.name) ?? [] }))
          .filter(({ items }) => items.length > 0)
          .map(({ group, items }) => (
            <Card key={group.name} className="bg-card/60 backdrop-blur">
              <CardHeader>
                <CardTitle>{group.name}</CardTitle>
                {group.help && <CardDescription>{group.help}</CardDescription>}
              </CardHeader>
              <CardContent className="grid gap-6">
                {items.map((setting) =>
                  setting.fixedBy ? (
                    <FixedRow key={setting.key} setting={setting} />
                  ) : setting.kind === 'bool' ? (
                    <BoolRow key={setting.key} setting={setting} />
                  ) : setting.key === 'general.api_key' ? (
                    <ApiKeyRow key={setting.key} setting={setting} />
                  ) : setting.kind === 'secret' ? (
                    <SecretRow key={setting.key} setting={setting} />
                  ) : setting.choices && setting.format !== 'list' ? (
                    <ChoiceRow key={setting.key} setting={setting} choices={setting.choices} />
                  ) : (
                    // The key includes the value so the field resets when the stored value changes.
                    <ValueRow key={`${setting.key}:${String(setting.value)}`} setting={setting} />
                  ),
                )}
                {group.test && (group.name === 'Metadata' ? <TmdbTest /> : <SavedTest action={group.test} />)}
                {group.name === 'Metadata' && <Credits />}
              </CardContent>
            </Card>
          ))}
        {settings.data && tab === 'downloads' && <TrackersCard />}
        {tab === 'storage' && <BackupsCard />}
      </div>
    </>
  )
}
