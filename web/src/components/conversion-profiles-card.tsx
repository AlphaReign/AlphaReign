import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { ChevronDownIcon, CopyIcon, Loader2Icon, PlusIcon, Trash2Icon } from 'lucide-react'
import { useId, useState, type FormEvent } from 'react'
import { toast } from 'sonner'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { versionsApi, type ConversionProfile, type ConversionSettings } from '@/lib/api'
import { OlderVersions } from '@/components/versions'
import { selectClass } from '@/lib/styles'
import { settingsWords } from '@/lib/versions'

interface Draft {
  name: string
  settings: ConversionSettings
}

const NEW: Draft = {
  name: '',
  settings: { copyPicture: true, maxHeight: 1080, maxMbps: 10, quality: 21, onlySmaller: false, surround: true, atmosFirst: true },
}

function ProfileForm({ initial, profile, onDone, onCopy }: { initial: Draft; profile?: ConversionProfile; onDone: () => void; onCopy?: () => void }) {
  const queryClient = useQueryClient()
  const id = useId()
  const [form, setForm] = useState(initial)
  const set = (change: Partial<ConversionSettings>) => setForm({ ...form, settings: { ...form.settings, ...change } })
  const done = (message: string) => {
    toast.success(message)
    void queryClient.invalidateQueries({ queryKey: ['conversion-profiles'] })
    onDone()
  }
  const save = useMutation({
    mutationFn: () => (profile ? versionsApi.updateProfile(profile.id, form) : versionsApi.createProfile(form)),
    onSuccess: ({ profile: saved }) =>
      done(saved.older > 0 ? `Saved. ${saved.older} ${saved.older === 1 ? 'version stays as it is' : 'versions stay as they are'}.` : 'Saved'),
    onError: (error) => toast.error(error.message),
  })
  const remove = useMutation({
    mutationFn: () => versionsApi.deleteProfile(profile!.id),
    onSuccess: () => done(`Removed ${profile!.name}. The versions it made stay.`),
    onError: (error) => toast.error(error.message),
  })
  const used = profile ? profile.libraryCount + profile.titleCount > 0 : false
  const { settings } = form
  const check = (label: string, help: string, value: boolean, onChange: (on: boolean) => void) => (
    <label className="flex items-start gap-2 text-sm">
      <input type="checkbox" className="mt-0.5 size-4 accent-[var(--primary)]" checked={value} onChange={(e) => onChange(e.target.checked)} />
      <span>
        {label}
        <span className="block text-xs text-muted-foreground">{help}</span>
      </span>
    </label>
  )
  function submit(event: FormEvent) {
    event.preventDefault()
    save.mutate()
  }
  return (
    <form onSubmit={submit} className="grid min-w-0 gap-5 rounded-xl border border-border/60 bg-background/40 p-4">
      <div className="grid max-w-sm gap-1.5">
        <Label htmlFor={`${id}-name`}>Name</Label>
        <Input id={`${id}-name`} required maxLength={64} value={form.name} onChange={(e) => setForm({ ...form, name: e.target.value })} />
        <p className="text-xs text-muted-foreground">Apps show it when somebody chooses between versions of a movie.</p>
      </div>
      <div className="grid gap-4 sm:grid-cols-3">
        <label className="grid content-start gap-1.5 text-sm">
          <span className="font-medium">Largest picture</span>
          <select className={selectClass} value={settings.maxHeight} onChange={(e) => set({ maxHeight: Number(e.target.value) })}>
            <option value={0}>As the original</option>
            <option value={2160}>4K</option>
            <option value={1080}>1080p</option>
            <option value={720}>720p</option>
          </select>
        </label>
        <label className="grid content-start gap-1.5 text-sm">
          <span className="font-medium">Quality of a converted picture</span>
          <select className={selectClass} value={settings.quality} onChange={(e) => set({ quality: Number(e.target.value) as ConversionSettings['quality'] })}>
            <option value={18}>18: looks like the original</option>
            <option value={21}>21: a third smaller</option>
            <option value={24}>24: small, fine detail goes</option>
          </select>
        </label>
        <label className="grid content-start gap-1.5 text-sm">
          <span className="font-medium">Convert pictures above (Mb/s)</span>
          <Input
            type="number"
            min={0}
            max={200}
            className="tabular-nums"
            disabled={!settings.copyPicture}
            value={settings.maxMbps}
            onChange={(e) => set({ maxMbps: Math.max(0, Math.round(Number(e.target.value) || 0)) })}
          />
          <span className="text-xs text-muted-foreground">0 is no limit.</span>
        </label>
      </div>
      <div className="grid gap-3">
        {check(
          'Keep the original picture where every device plays it',
          'Then nothing of it is lost and it takes a minute, not an hour. Otherwise the picture is always converted to HEVC.',
          settings.copyPicture,
          (copyPicture) => set({ copyPicture }),
        )}
        {check(
          'Only when the file becomes at least a quarter smaller',
          'A short test shows it before a movie is converted. The others are left alone, with the reason.',
          settings.onlySmaller,
          (onlySmaller) => set({ onlySmaller }),
        )}
        {check('HDR becomes SDR', 'For screens that show no HDR. The picture is always converted then.', settings.sdr ?? false, (sdr) => set({ sdr }))}
        {check('Surround sound beside stereo', 'As E-AC-3 5.1, for movies that have it.', settings.surround, (surround) => set({ surround }))}
        {check('Dolby Atmos first', 'A track with Atmos becomes the one that plays by itself.', settings.atmosFirst, (atmosFirst) => set({ atmosFirst }))}
      </div>
      <p className="text-xs text-muted-foreground">
        Every sound track and subtitle comes along, and the original file is not changed. A change here counts for what is made from now on; versions that are
        there stay as they are, and you can have them made again.
      </p>
      <div className="flex flex-wrap gap-2">
        <Button type="submit" disabled={save.isPending}>
          {save.isPending && <Loader2Icon className="animate-spin" />} Save
        </Button>
        <Button type="button" variant="ghost" onClick={onDone}>
          Cancel
        </Button>
        {onCopy && (
          <Button type="button" variant="ghost" onClick={onCopy}>
            <CopyIcon /> Copy
          </Button>
        )}
        {profile && (
          <Button
            type="button"
            variant="ghost"
            className="ml-auto text-destructive"
            disabled={remove.isPending || used}
            title={used ? 'A profile that a library or a title uses cannot be removed' : undefined}
            onClick={() => remove.mutate()}
          >
            <Trash2Icon /> Remove
          </Button>
        )}
      </div>
    </form>
  )
}

/** The conversion profiles: what the versions beside the originals look like. */
export function ConversionProfilesCard() {
  const profiles = useQuery({ queryKey: ['conversion-profiles'], queryFn: versionsApi.profiles })
  const [open, setOpen] = useState<number | null>(null)
  const [draft, setDraft] = useState<Draft | null>(null)
  return (
    <Card className="bg-card/60 backdrop-blur">
      <CardHeader>
        <CardTitle>Conversion profiles</CardTitle>
        <CardDescription>
          A library can keep a second version of its movies beside the originals, made while nobody watches. A profile says what that version is like. Choose the
          profiles of a library under Libraries.
        </CardDescription>
      </CardHeader>
      <CardContent className="grid min-w-0 grid-cols-1 gap-3">
        {profiles.isError && <p className="text-sm text-destructive">Could not load conversion profiles: {profiles.error.message}</p>}
        {(profiles.data?.profiles ?? []).map((profile) => (
          <div key={profile.id} className="min-w-0">
            <button
              type="button"
              aria-expanded={open === profile.id}
              onClick={() => setOpen(open === profile.id ? null : profile.id)}
              className="flex w-full items-center gap-3 rounded-lg py-2 text-left outline-none focus-visible:ring-2 focus-visible:ring-ring"
            >
              <ChevronDownIcon
                className={`size-4 shrink-0 text-muted-foreground transition-transform ${open === profile.id ? '' : '-rotate-90'}`}
                aria-hidden
              />
              <span className="min-w-0 flex-1">
                <span className="block font-medium">{profile.name}</span>
                <span className="block text-xs text-muted-foreground">{settingsWords(profile.settings)}</span>
              </span>
              {profile.libraryCount > 0 && (
                <Badge variant="outline">
                  {profile.libraryCount} {profile.libraryCount === 1 ? 'library' : 'libraries'}
                </Badge>
              )}
              {profile.titleCount > 0 && (
                <Badge variant="outline">
                  {profile.titleCount} {profile.titleCount === 1 ? 'title' : 'titles'}
                </Badge>
              )}
            </button>
            <OlderVersions profile={profile} />
            {open === profile.id && (
              <ProfileForm
                initial={{ name: profile.name, settings: profile.settings }}
                profile={profile}
                onDone={() => setOpen(null)}
                onCopy={() => {
                  setOpen(null)
                  setDraft({ name: `${profile.name} (copy)`, settings: profile.settings })
                }}
              />
            )}
          </div>
        ))}
        {draft ? (
          <ProfileForm initial={draft} onDone={() => setDraft(null)} />
        ) : (
          <div>
            <Button variant="outline" onClick={() => setDraft(NEW)}>
              <PlusIcon /> Add a conversion profile
            </Button>
          </div>
        )}
      </CardContent>
    </Card>
  )
}
