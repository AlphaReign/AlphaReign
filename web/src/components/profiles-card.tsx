import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { ChevronDownIcon, Loader2Icon, PlusIcon, Trash2Icon } from 'lucide-react'
import { useState, type FormEvent } from 'react'
import { toast } from 'sonner'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { api, type CustomFormat, type QualityProfile, type QualityProfileInput } from '@/lib/api'

function toInput(profile: QualityProfile): QualityProfileInput {
  return {
    name: profile.name,
    qualities: profile.qualities,
    cutoff: profile.cutoff,
    upgradesAllowed: profile.upgradesAllowed,
    minFormatScore: profile.minFormatScore,
    formatScores: profile.formatScores,
  }
}

const EMPTY: QualityProfileInput = { name: '', qualities: [], cutoff: null, upgradesAllowed: false, minFormatScore: 0, formatScores: {} }

function ProfileForm({
  initial,
  profile,
  qualities,
  formats,
  onDone,
}: {
  initial: QualityProfileInput
  profile?: QualityProfile
  qualities: string[]
  formats: CustomFormat[]
  onDone: () => void
}) {
  const queryClient = useQueryClient()
  const [form, setForm] = useState(initial)
  const done = (message: string) => {
    toast.success(message)
    void queryClient.invalidateQueries({ queryKey: ['quality-profiles'] })
    onDone()
  }
  const save = useMutation({
    mutationFn: () => (profile ? api.updateQualityProfile(profile.id, form) : api.createQualityProfile(form)),
    onSuccess: () => done('Saved'),
    onError: (error) => toast.error(error.message),
  })
  const remove = useMutation({
    mutationFn: () => api.deleteQualityProfile(profile!.id),
    onSuccess: () => done(`Removed ${profile!.name}`),
    onError: (error) => toast.error(error.message),
  })
  function toggle(quality: string, on: boolean) {
    // The profile keeps AlphaReign's own order, best first, whatever order the boxes were ticked in.
    const chosen = new Set(form.qualities)
    if (on) chosen.add(quality)
    else chosen.delete(quality)
    // A cutoff that is no longer in the profile is dropped with its quality.
    setForm({
      ...form,
      qualities: qualities.filter((q) => chosen.has(q)),
      cutoff: form.cutoff && chosen.has(form.cutoff) ? form.cutoff : null,
    })
  }
  function submit(event: FormEvent) {
    event.preventDefault()
    save.mutate()
  }
  return (
    <form onSubmit={submit} className="grid min-w-0 gap-5 rounded-xl border border-border/60 bg-background/40 p-4">
      <div className="grid max-w-sm gap-1.5">
        <Label htmlFor={`profile-name-${profile?.id ?? 'new'}`}>Name</Label>
        <Input
          id={`profile-name-${profile?.id ?? 'new'}`}
          required
          maxLength={64}
          value={form.name}
          onChange={(e) => setForm({ ...form, name: e.target.value })}
        />
      </div>
      <fieldset>
        <legend className="mb-2 text-sm font-medium">Allowed qualities, best first</legend>
        <div className="grid grid-cols-2 gap-x-4 gap-y-1.5 sm:grid-cols-3 lg:grid-cols-4">
          {qualities.map((quality) => (
            <label key={quality} className="flex items-center gap-2 text-sm">
              <input
                type="checkbox"
                className="size-4 accent-[var(--primary)]"
                checked={form.qualities.includes(quality)}
                onChange={(e) => toggle(quality, e.target.checked)}
              />
              {quality}
            </label>
          ))}
        </div>
        <p className="mt-2 text-xs text-muted-foreground">
          The best allowed quality that is available is taken. CAM, BR-DISK, Raw-HD and Unknown are best left off.
        </p>
      </fieldset>
      <fieldset className="grid gap-3">
        <legend className="mb-2 text-sm font-medium">Upgrades</legend>
        <label className="flex items-center gap-2 text-sm">
          <input
            type="checkbox"
            className="size-4 accent-[var(--primary)]"
            checked={form.upgradesAllowed}
            onChange={(e) => setForm({ ...form, upgradesAllowed: e.target.checked })}
          />
          Replace a kept file when a better quality appears
        </label>
        <label className="flex flex-wrap items-center gap-2 text-sm">
          Stop upgrading at
          <select
            className="h-9 rounded-lg border border-input bg-transparent px-2.5 text-sm outline-none focus-visible:border-ring focus-visible:ring-3 focus-visible:ring-ring/50 disabled:opacity-50 dark:bg-input/30"
            value={form.cutoff ?? ''}
            disabled={!form.upgradesAllowed}
            onChange={(e) => setForm({ ...form, cutoff: e.target.value || null })}
          >
            <option value="">the best quality in the profile</option>
            {form.qualities.map((quality) => (
              <option key={quality} value={quality}>
                {quality}
              </option>
            ))}
          </select>
        </label>
        <p className="text-xs text-muted-foreground">
          Upgrades run a few titles at a time, every six hours. Files in just-in-time libraries are never upgraded.
        </p>
      </fieldset>
      {formats.length > 0 && (
        <fieldset>
          <legend className="mb-2 text-sm font-medium">Custom format scores</legend>
          <div className="grid gap-2 sm:grid-cols-2">
            {formats.map((format) => (
              <label key={format.id} className="flex items-center justify-between gap-3 text-sm">
                <span className="truncate">{format.name}</span>
                <Input
                  type="number"
                  className="w-28 tabular-nums"
                  min={-100000}
                  max={100000}
                  value={form.formatScores[String(format.id)] ?? 0}
                  onChange={(e) => setForm({ ...form, formatScores: { ...form.formatScores, [String(format.id)]: Number(e.target.value) || 0 } })}
                />
              </label>
            ))}
            <label className="flex items-center justify-between gap-3 text-sm font-medium">
              <span>Lowest score a release may have</span>
              <Input
                type="number"
                className="w-28 tabular-nums"
                min={-100000}
                max={100000}
                value={form.minFormatScore}
                onChange={(e) => setForm({ ...form, minFormatScore: Number(e.target.value) || 0 })}
              />
            </label>
          </div>
          <p className="mt-2 text-xs text-muted-foreground">
            A release's score is the sum for every format it matches. Among releases of the same quality the higher score wins.
          </p>
        </fieldset>
      )}
      <div className="flex flex-wrap gap-2">
        <Button type="submit" disabled={save.isPending}>
          {save.isPending && <Loader2Icon className="animate-spin" />} Save
        </Button>
        <Button type="button" variant="ghost" onClick={onDone}>
          Cancel
        </Button>
        {profile && (
          <Button
            type="button"
            variant="ghost"
            className="ml-auto text-destructive"
            disabled={remove.isPending || profile.libraryCount > 0}
            title={profile.libraryCount > 0 ? 'A profile that a library uses cannot be removed' : undefined}
            onClick={() => remove.mutate()}
          >
            <Trash2Icon /> Remove
          </Button>
        )}
      </div>
    </form>
  )
}

export function ProfilesCard() {
  const profiles = useQuery({ queryKey: ['quality-profiles'], queryFn: api.qualityProfiles })
  const formats = useQuery({ queryKey: ['custom-formats'], queryFn: api.customFormats })
  const [open, setOpen] = useState<number | 'new' | null>(null)
  const qualities = profiles.data?.qualities ?? []
  const formatList = formats.data?.customFormats ?? []
  return (
    <Card className="bg-card/60 backdrop-blur">
      <CardHeader>
        <CardTitle>Quality profiles</CardTitle>
        <CardDescription>Which qualities a library accepts, and how custom formats are scored in it.</CardDescription>
      </CardHeader>
      <CardContent className="grid min-w-0 grid-cols-1 gap-3">
        {profiles.isError && <p className="text-sm text-destructive">Could not load profiles: {profiles.error.message}</p>}
        {(profiles.data?.qualityProfiles ?? []).map((profile) => (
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
              <span className="font-medium">{profile.name}</span>
              <span className="min-w-0 flex-1 truncate text-xs text-muted-foreground">{profile.qualities.join(', ')}</span>
              {profile.libraryCount > 0 && (
                <Badge variant="outline">
                  {profile.libraryCount} {profile.libraryCount === 1 ? 'library' : 'libraries'}
                </Badge>
              )}
            </button>
            {open === profile.id && (
              <ProfileForm initial={toInput(profile)} profile={profile} qualities={qualities} formats={formatList} onDone={() => setOpen(null)} />
            )}
          </div>
        ))}
        {open === 'new' ? (
          <ProfileForm initial={EMPTY} qualities={qualities} formats={formatList} onDone={() => setOpen(null)} />
        ) : (
          <div>
            <Button variant="outline" onClick={() => setOpen('new')}>
              <PlusIcon /> Add a quality profile
            </Button>
          </div>
        )}
      </CardContent>
    </Card>
  )
}
