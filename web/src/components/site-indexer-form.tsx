import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { DownloadCloudIcon, Loader2Icon, PlugZapIcon, SearchIcon } from 'lucide-react'
import { useId, useMemo, useState, type FormEvent } from 'react'
import { toast } from 'sonner'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Switch } from '@/components/ui/switch'
import { api, type SiteDefinition } from '@/lib/api'
import { selectClass as baseSelectClass } from '@/lib/styles'

const selectClass = `${baseSelectClass} w-full`

const ACCESS: Record<string, string> = { public: 'Public', 'semi-private': 'Needs an account', private: 'Private' }
const EMPTY_DEFINITIONS: SiteDefinition[] = []

/** One thing a site asks for: a text, a secret, a switch or a choice. Notes are shown as they are. */
/** The definitions were written for Sonarr and Radarr. AlphaReign reads release names the same way, so their options apply to AlphaReign. */
function ownWords(label: string): string {
  return label.replace(/\bSonarr (and|or|\/) Radarr\b/g, 'AlphaReign').replace(/\b(Sonarr|Radarr)\b/g, 'AlphaReign')
}

function SettingField({ setting, value, onChange }: { setting: SiteDefinition['settings'][number]; value: string; onChange: (value: string) => void }) {
  const id = useId()
  if (setting.kind.startsWith('info')) {
    // The definitions write their notes with a little HTML; only the words are shown.
    const words = setting.default
      .replace(/<[^>]+>/g, ' ')
      .replace(/\s+/g, ' ')
      .trim()
    return words ? <p className="text-xs text-muted-foreground sm:col-span-2">{words}</p> : null
  }
  if (setting.kind === 'checkbox') {
    return (
      <div className="flex items-center gap-3">
        <Switch id={id} checked={value === 'true'} onCheckedChange={(checked) => onChange(checked ? 'true' : 'false')} />
        <Label htmlFor={id}>{ownWords(setting.label)}</Label>
      </div>
    )
  }
  return (
    <div className="grid gap-1.5">
      <Label htmlFor={id}>{ownWords(setting.label)}</Label>
      {setting.kind === 'select' ? (
        <select id={id} className={selectClass} value={value} onChange={(e) => onChange(e.target.value)}>
          {setting.options.map(([option, label]) => (
            <option key={option} value={option}>
              {label}
            </option>
          ))}
        </select>
      ) : (
        <Input id={id} type={setting.kind === 'password' ? 'password' : 'text'} autoComplete="off" value={value} onChange={(e) => onChange(e.target.value)} />
      )}
    </div>
  )
}

/** Add a torrent site that AlphaReign searches itself, from the definitions of the Jackett project. */
/** A saved site as the form starts with it. */
interface Saved {
  indexerId: number
  definition: SiteDefinition
  name: string
  url: string
  config: Record<string, string>
  savedSecrets: string[]
}

/** The form for a site that is saved already. It loads the site's settings first. */
export function EditSiteIndexer({ indexer, onDone }: { indexer: { id: number; name: string; url: string }; onDone: () => void }) {
  const definitions = useQuery({ queryKey: ['site-definitions'], queryFn: api.siteDefinitions })
  const saved = useQuery({ queryKey: ['site-settings', indexer.id], queryFn: () => api.siteSettings(indexer.id), gcTime: 0 })
  if (definitions.isError || saved.isError) {
    return <p className="text-sm text-destructive">Could not load the site: {(definitions.error ?? saved.error)?.message}</p>
  }
  if (!definitions.data || !saved.data) return <p className="text-sm text-muted-foreground">Loading…</p>
  const definition = definitions.data.definitions.find((d) => d.id === saved.data.definitionId)
  if (!definition) {
    return <p className="text-sm text-destructive">The definition of this site is not here any more. Fetch the site definitions again.</p>
  }
  // Settings the definition gained since the site was saved start at the definition's value.
  const defaults = Object.fromEntries(definition.settings.filter((s) => !s.kind.startsWith('info')).map((s) => [s.name, s.default]))
  const secrets = Object.fromEntries(saved.data.savedSecrets.map((name) => [name, '']))
  return (
    <SiteIndexerForm
      onDone={onDone}
      saved={{
        indexerId: indexer.id,
        definition,
        name: indexer.name,
        url: indexer.url,
        config: { ...defaults, ...secrets, ...saved.data.config },
        savedSecrets: saved.data.savedSecrets,
      }}
    />
  )
}

export function SiteIndexerForm({ onDone, saved }: { onDone: () => void; saved?: Saved }) {
  const queryClient = useQueryClient()
  const definitions = useQuery({ queryKey: ['site-definitions'], queryFn: api.siteDefinitions })
  const [filter, setFilter] = useState('')
  const [chosen, setChosen] = useState<SiteDefinition | null>(saved?.definition ?? null)
  const [name, setName] = useState(saved?.name ?? '')
  const [url, setUrl] = useState(saved?.url ?? '')
  const [config, setConfig] = useState<Record<string, string>>(saved?.config ?? {})
  const [result, setResult] = useState<{ ok: boolean; message: string } | null>(null)
  const ids = { filter: useId(), name: useId(), url: useId() }

  const update = useMutation({
    mutationFn: api.updateSiteDefinitions,
    onSuccess: ({ count }) => {
      toast.success(`${count} site definitions are here now`)
      void queryClient.invalidateQueries({ queryKey: ['site-definitions'] })
    },
    onError: (error) => toast.error(error.message),
  })
  const body = () => ({ name, definitionId: chosen?.id ?? '', url, config, indexerId: saved?.indexerId })
  const test = useMutation({
    mutationFn: () => api.testSite(body()),
    onSuccess: ({ found }) => setResult({ ok: true, message: `The site answered with ${found} ${found === 1 ? 'release' : 'releases'}.` }),
    onError: (error) => setResult({ ok: false, message: error.message }),
  })
  const create = useMutation({
    mutationFn: () => (saved ? api.updateSite(saved.indexerId, body()) : api.createSite(body())),
    onSuccess: ({ indexer }) => {
      toast.success(saved ? `Saved ${indexer.name}` : `Added ${indexer.name}`)
      void queryClient.invalidateQueries({ queryKey: ['indexers'] })
      void queryClient.invalidateQueries({ queryKey: ['home'] })
      onDone()
    },
    onError: (error) => setResult({ ok: false, message: error.message }),
  })

  const all = definitions.data?.definitions ?? EMPTY_DEFINITIONS
  const shown = useMemo(() => {
    const words = filter.trim().toLowerCase()
    return all.filter((d) => !words || d.name.toLowerCase().includes(words) || d.id.includes(words) || d.language.toLowerCase().includes(words)).slice(0, 60)
  }, [all, filter])

  function choose(definition: SiteDefinition) {
    setChosen(definition)
    setName(definition.name)
    setUrl('')
    setResult(null)
    // Each setting starts at the definition's own value.
    setConfig(Object.fromEntries(definition.settings.filter((s) => !s.kind.startsWith('info')).map((s) => [s.name, s.default])))
  }
  function submit(event: FormEvent) {
    event.preventDefault()
    create.mutate()
  }

  if (!chosen) {
    return (
      <div className="grid gap-4 rounded-xl border border-dashed border-border/70 p-4">
        <div className="flex flex-wrap items-end gap-2">
          <div className="grid min-w-56 flex-1 gap-1.5">
            <Label htmlFor={ids.filter}>Find a torrent site</Label>
            <div className="relative">
              <SearchIcon className="pointer-events-none absolute left-2.5 top-1/2 size-4 -translate-y-1/2 text-muted-foreground" />
              <Input id={ids.filter} className="pl-8" placeholder="Name or language" value={filter} onChange={(e) => setFilter(e.target.value)} />
            </div>
          </div>
          <Button type="button" variant="outline" disabled={update.isPending} onClick={() => update.mutate()}>
            {update.isPending ? <Loader2Icon className="animate-spin" /> : <DownloadCloudIcon />}
            {all.length === 0 ? 'Fetch the site definitions' : 'Fetch the newest definitions'}
          </Button>
          <Button type="button" variant="ghost" onClick={onDone}>
            Cancel
          </Button>
        </div>
        {definitions.data && all.length === 0 && (
          <p className="text-sm text-muted-foreground">
            AlphaReign searches these sites with the definitions of the Jackett project. They are not part of AlphaReign: press the button to fetch them (about
            590 sites).
          </p>
        )}
        {all.length > 0 && (
          <ul className="grid max-h-80 gap-1 overflow-y-auto">
            {shown.map((definition) => (
              <li key={definition.id}>
                <button
                  type="button"
                  disabled={definition.unsupported !== null}
                  onClick={() => choose(definition)}
                  className="flex w-full flex-wrap items-center gap-2 rounded-lg px-2 py-1.5 text-left text-sm hover:bg-muted disabled:opacity-50 disabled:hover:bg-transparent"
                >
                  <span className="font-medium">{definition.name}</span>
                  <Badge variant="outline">{ACCESS[definition.access] ?? definition.access}</Badge>
                  <span className="text-xs text-muted-foreground">{definition.language}</span>
                  {definition.unsupported && <span className="text-xs text-muted-foreground">Not yet: {definition.unsupported}</span>}
                </button>
              </li>
            ))}
            {shown.length === 0 && <li className="px-2 py-1.5 text-sm text-muted-foreground">No site has that name.</li>}
          </ul>
        )}
        {all.length > 0 && (
          <p className="text-xs text-muted-foreground">
            {all.length} sites, {all.filter((d) => d.unsupported === null).length} of which AlphaReign can use.
            {shown.length > 0 && ' The first 60 that fit are shown.'}
          </p>
        )}
      </div>
    )
  }

  return (
    <form onSubmit={submit} className="grid gap-4 rounded-xl border border-dashed border-border/70 p-4">
      <div>
        <p className="flex flex-wrap items-center gap-2 font-medium">
          {chosen.name}
          <Badge variant="outline">{ACCESS[chosen.access] ?? chosen.access}</Badge>
        </p>
        {chosen.description && <p className="mt-1 text-xs text-muted-foreground">{chosen.description}</p>}
        {chosen.warning && <p className="mt-1 text-xs text-amber-600 dark:text-amber-400">{chosen.warning}</p>}
      </div>
      <div className="grid gap-4 sm:grid-cols-2">
        <div className="grid gap-1.5">
          <Label htmlFor={ids.name}>Name</Label>
          <Input id={ids.name} required maxLength={64} value={name} onChange={(e) => setName(e.target.value)} />
        </div>
        <div className="grid gap-1.5">
          <Label htmlFor={ids.url}>Address (empty uses {chosen.address ?? 'the usual one'})</Label>
          <Input id={ids.url} type="url" placeholder={chosen.address ?? ''} value={url} onChange={(e) => setUrl(e.target.value)} />
        </div>
        {chosen.settings.map((setting) => (
          <SettingField
            key={setting.name}
            setting={setting}
            value={config[setting.name] ?? ''}
            onChange={(value) => {
              setConfig({ ...config, [setting.name]: value })
              setResult(null)
            }}
          />
        ))}
      </div>
      {saved && saved.savedSecrets.length > 0 && (
        <p className="text-xs text-muted-foreground">
          Saved passwords, cookies and keys are not shown. Leave such a field empty to keep what is saved; type in it to replace it.
        </p>
      )}
      {result && (
        <p
          role={result.ok ? 'status' : 'alert'}
          className={`rounded-lg border px-3 py-2 text-sm ${result.ok ? 'border-emerald-500/30 bg-emerald-500/10' : 'border-destructive/30 bg-destructive/10 text-destructive'}`}
        >
          {result.message}
        </p>
      )}
      <div className="flex flex-wrap gap-2">
        <Button type="submit" disabled={create.isPending}>
          {create.isPending && <Loader2Icon className="animate-spin" />} Save
        </Button>
        <Button type="button" variant="outline" disabled={test.isPending} onClick={() => test.mutate()}>
          {test.isPending ? <Loader2Icon className="animate-spin" /> : <PlugZapIcon />} Test
        </Button>
        {!saved && (
          <Button type="button" variant="ghost" onClick={() => setChosen(null)}>
            Another site
          </Button>
        )}
        <Button type="button" variant="ghost" onClick={onDone}>
          Cancel
        </Button>
      </div>
    </form>
  )
}
