import { useId, useState, type ReactNode } from 'react'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Switch } from '@/components/ui/switch'
import type { LibraryKind, TypeSettings } from '@/lib/api'
import { selectClass } from '@/lib/styles'

export const TYPE_SETTINGS_DEFAULT: TypeSettings = {
  dualAudio: 'any',
  anidb: true,
  absoluteNumbers: true,
  searchAfterDays: null,
  maxGb: null,
  albumKinds: null,
  checkComplete: null,
  writeTags: null,
}

export const TYPE_SETTINGS_TITLE: Record<LibraryKind, string> = {
  movie: 'Movie settings',
  series: 'Series settings',
  anime: 'Anime settings',
  music: 'Music settings',
}

function Row({ id, label, help, children }: { id: string; label: string; help: string; children: ReactNode }) {
  return (
    <div className="flex flex-wrap items-start justify-between gap-x-4 gap-y-2">
      <div className="min-w-0 flex-1 basis-64">
        <Label htmlFor={id}>{label}</Label>
        <p className="text-xs text-muted-foreground">{help}</p>
      </div>
      {children}
    </div>
  )
}

/** A field that may be left empty: empty takes the setting made for the whole app. */
function OptionalField({
  id,
  value,
  onCommit,
  lazy,
  disabled,
  number,
  max,
}: {
  id: string
  value: string
  onCommit: (text: string) => void
  lazy: boolean
  disabled?: boolean
  number?: boolean
  max?: number
}) {
  // While the person types, the field shows what was typed; a saved value shows again after.
  const [draft, setDraft] = useState<string | null>(null)
  return (
    <Input
      id={id}
      type={number ? 'number' : 'text'}
      min={number ? 0 : undefined}
      max={max}
      maxLength={number ? undefined : 100}
      className={number ? 'w-32' : 'w-56'}
      placeholder="Default"
      disabled={disabled}
      value={draft ?? value}
      onChange={(e) => {
        setDraft(e.target.value)
        if (!lazy) onCommit(e.target.value)
      }}
      onBlur={() => {
        if (lazy && draft !== null && draft !== value) onCommit(draft)
        setDraft(null)
      }}
    />
  )
}

/** Yes, no, or the setting made for the whole app. */
function OptionalSwitch({
  id,
  value,
  onChange,
  disabled,
}: {
  id: string
  value: boolean | null
  onChange: (value: boolean | null) => void
  disabled?: boolean
}) {
  return (
    <select
      id={id}
      className={`${selectClass} w-32`}
      disabled={disabled}
      value={value === null ? '' : value ? 'yes' : 'no'}
      onChange={(e) => onChange(e.target.value === '' ? null : e.target.value === 'yes')}
    >
      <option value="">Default</option>
      <option value="yes">Yes</option>
      <option value="no">No</option>
    </select>
  )
}

const toNumber = (text: string): number | null => (text.trim() === '' || Number.isNaN(Number(text)) ? null : Math.max(0, Math.round(Number(text))))

/**
 * The settings that only one type of library has. `lazy` waits with a typed value until the
 * person leaves the field: for a library that is saved at each change.
 */
export function TypeSettingsFields({
  kind,
  value,
  onChange,
  lazy = false,
  disabled,
}: {
  kind: LibraryKind
  value: TypeSettings
  onChange: (next: TypeSettings) => void
  lazy?: boolean
  disabled?: boolean
}) {
  const id = useId()
  const set = (change: Partial<TypeSettings>) => onChange({ ...value, ...change })
  return (
    <div className="grid gap-4">
      {kind === 'anime' && (
        <>
          <Row
            id={`${id}-dub`}
            label="Dual audio"
            help="Releases that have the dub beside the original sound: named Dual Audio, Multi Audio, Dual or Dubbed. Preferred, they go before everything else this library prefers."
          >
            <select
              id={`${id}-dub`}
              className={`${selectClass} w-56`}
              disabled={disabled}
              value={value.dualAudio}
              onChange={(e) => set({ dualAudio: e.target.value as TypeSettings['dualAudio'] })}
            >
              <option value="any">Take any sound</option>
              <option value="prefer">Prefer dual audio</option>
              <option value="require">Only dual audio</option>
            </select>
          </Row>
          <Row
            id={`${id}-anidb`}
            label="Ask AniDB about the files"
            help="AniDB tells which anime, episode and group a file is, by its content. It also needs your AniDB account under Settings, Anime."
          >
            <Switch id={`${id}-anidb`} checked={value.anidb} disabled={disabled} onCheckedChange={(anidb) => set({ anidb })} />
          </Row>
          <Row
            id={`${id}-absolute`}
            label="Search by absolute number"
            help="Also look for the number counted from the first episode, as in “Show - 37”. Turn it off for anime that is released with seasons, as in S02E12."
          >
            <Switch id={`${id}-absolute`} checked={value.absoluteNumbers} disabled={disabled} onCheckedChange={(absoluteNumbers) => set({ absoluteNumbers })} />
          </Row>
        </>
      )}
      {kind === 'movie' && (
        <Row
          id={`${id}-wait`}
          label="Days to wait after a movie comes out"
          help="A movie is not searched for before this many days after its release. Empty takes the number under Settings, Quality."
        >
          <OptionalField
            id={`${id}-wait`}
            number
            max={365}
            lazy={lazy}
            disabled={disabled}
            value={value.searchAfterDays?.toString() ?? ''}
            onCommit={(text) => set({ searchAfterDays: toNumber(text) })}
          />
        </Row>
      )}
      {kind !== 'music' && (
        <Row
          id={`${id}-size`}
          label={kind === 'movie' ? 'Largest movie (GB)' : 'Largest episode (GB)'}
          help="A larger release is not taken. 0 is no limit for this library. Empty takes the number under Settings, Quality."
        >
          <OptionalField
            id={`${id}-size`}
            number
            max={1000}
            lazy={lazy}
            disabled={disabled}
            value={value.maxGb?.toString() ?? ''}
            onCommit={(text) => set({ maxGb: toNumber(text) })}
          />
        </Row>
      )}
      {kind === 'music' && (
        <>
          <Row
            id={`${id}-kinds`}
            label="Kinds of albums to list"
            help="With commas between: album, ep, single, live, compilation, soundtrack, remix, demo. Empty takes the list under Settings. Press Refresh on an artist to apply a change."
          >
            <OptionalField
              id={`${id}-kinds`}
              lazy={lazy}
              disabled={disabled}
              value={value.albumKinds ?? ''}
              onCommit={(text) => set({ albumKinds: text.trim() === '' ? null : text.trim() })}
            />
          </Row>
          <Row id={`${id}-complete`} label="Refuse an album with tracks missing" help="A download with fewer tracks than the album has is not taken.">
            <OptionalSwitch id={`${id}-complete`} value={value.checkComplete} disabled={disabled} onChange={(checkComplete) => set({ checkComplete })} />
          </Row>
          <Row id={`${id}-tags`} label="Write tags in new albums" help="The artist, the album name and the year are written in the sound files.">
            <OptionalSwitch id={`${id}-tags`} value={value.writeTags} disabled={disabled} onChange={(writeTags) => set({ writeTags })} />
          </Row>
        </>
      )}
    </div>
  )
}
