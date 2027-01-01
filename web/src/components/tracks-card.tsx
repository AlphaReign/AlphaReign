import { useQuery } from '@tanstack/react-query'
import { useId } from 'react'

import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { Label } from '@/components/ui/label'
import { Switch } from '@/components/ui/switch'
import { useSavePreferences } from '@/hooks/use-preferences'
import { useStreaming } from '@/hooks/use-streaming'
import { api, type SubtitleKind } from '@/lib/api'
import { selectClass } from '@/lib/styles'
import { languages, subtitleChange, subtitleValue } from '@/lib/track-choice'

const KINDS: { value: SubtitleKind; name: string }[] = [
  { value: 'full', name: 'Every line' },
  { value: 'hearing_impaired', name: 'For the hard of hearing' },
  { value: 'forced', name: 'Only signs and foreign lines' },
]

/** Whether subtitles and sound are remembered for each show, and the ones for shows never chosen for. */
export function TracksCard() {
  const id = useId()
  const streaming = useStreaming()
  const preferences = useQuery({ queryKey: ['preferences'], queryFn: api.preferences, staleTime: Infinity })
  const save = useSavePreferences()
  if (!streaming) return null
  const tracks = preferences.data?.preferences.tracks
  const busy = save.isPending || !preferences.data
  const subtitle = tracks?.subtitle
  return (
    <Card className="bg-card/60 backdrop-blur">
      <CardHeader>
        <CardTitle>Subtitles and sound</CardTitle>
        <CardDescription>What you pick in the player&apos;s menu can hold for the whole show, on every device of yours.</CardDescription>
      </CardHeader>
      <CardContent className="grid gap-4">
        <div className="flex items-center justify-between gap-4">
          <div className="min-w-0 flex-1">
            <Label htmlFor={`${id}-remember`}>Remember for each show</Label>
            <p className="text-xs text-muted-foreground">Off: every episode starts with the languages below.</p>
          </div>
          <Switch id={`${id}-remember`} checked={tracks?.remember ?? true} disabled={busy} onCheckedChange={(remember) => save.mutate({ tracks: { remember } })} />
        </div>
        <div className="flex flex-wrap items-center justify-between gap-x-4 gap-y-2">
          <div className="min-w-48 flex-1">
            <Label htmlFor={`${id}-subtitle`}>Subtitles</Label>
            <p className="text-xs text-muted-foreground">For shows and movies you have picked nothing for.</p>
          </div>
          <div className="flex flex-wrap gap-2">
            <select
              id={`${id}-subtitle`}
              className={`${selectClass} w-44`}
              value={subtitleValue(tracks)}
              disabled={busy}
              onChange={(e) => save.mutate({ tracks: subtitleChange(tracks, e.target.value) })}
            >
              <option value="">As the file has it</option>
              <option value="off">Off</option>
              <Languages known={subtitle && subtitle !== 'off' ? subtitle.language : null} />
            </select>
            {subtitle && subtitle !== 'off' && (
              <select
                aria-label="Kind of subtitles"
                className={`${selectClass} w-56`}
                value={subtitle.kind ?? 'full'}
                disabled={busy}
                onChange={(e) => save.mutate({ tracks: { subtitle: { ...subtitle, kind: e.target.value as SubtitleKind } } })}
              >
                {KINDS.map((k) => (
                  <option key={k.value} value={k.value}>
                    {k.name}
                  </option>
                ))}
              </select>
            )}
          </div>
        </div>
        <div className="flex flex-wrap items-center justify-between gap-x-4 gap-y-2">
          <div className="min-w-48 flex-1">
            <Label htmlFor={`${id}-audio`}>Sound</Label>
            <p className="text-xs text-muted-foreground">Where a file does not have it, its own first sound plays.</p>
          </div>
          <select
            id={`${id}-audio`}
            className={`${selectClass} w-44`}
            value={tracks?.audio?.language ?? ''}
            disabled={busy}
            onChange={(e) => save.mutate({ tracks: { audio: e.target.value === '' ? null : { language: e.target.value } } })}
          >
            <option value="">As the file has it</option>
            <Languages known={tracks?.audio?.language ?? null} />
          </select>
        </div>
      </CardContent>
    </Card>
  )
}

/** The languages to choose from, with the one that is chosen, as an app may have chosen another. */
function Languages({ known }: { known: string | null | undefined }) {
  const all = languages()
  return (
    <>
      {known && !all.some((l) => l.code === known) && <option value={known}>{known}</option>}
      {all.map((l) => (
        <option key={l.code} value={l.code}>
          {l.name}
        </option>
      ))}
    </>
  )
}
