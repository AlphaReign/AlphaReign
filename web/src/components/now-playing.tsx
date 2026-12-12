import { useQuery } from '@tanstack/react-query'
import { MonitorPlayIcon } from 'lucide-react'
import { Link } from 'react-router-dom'
import { Badge } from '@/components/ui/badge'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { api, type NowPlayingSession, type StreamingLoad } from '@/lib/api'
import { formatDuration } from '@/lib/format'
import { reasonWords } from '@/lib/play-reasons'

const HARDWARE: Record<string, string> = {
  none: 'on the processor',
  videotoolbox: 'with VideoToolbox',
  qsv: 'with Intel Quick Sync',
  vaapi: 'with VA-API',
  nvenc: 'with NVENC',
}

const METHOD: Record<NowPlayingSession['method'], string> = {
  direct: 'The file as it is',
  remux: 'Repackaged',
  transcode: 'Converted',
}

/** "1:02:05" or "4:10". */
function clock(seconds: number): string {
  const s = Math.max(0, Math.floor(seconds))
  const h = Math.floor(s / 3600)
  const m = Math.floor((s % 3600) / 60)
  const rest = String(s % 60).padStart(2, '0')
  return h > 0 ? `${h}:${String(m).padStart(2, '0')}:${rest}` : `${m}:${rest}`
}

function what(s: NowPlayingSession): string {
  const title = s.title ?? `Item ${s.itemId}`
  if (s.season != null && s.episode != null) return `${title} · S${s.season} E${s.episode}${s.episodeName ? ` · ${s.episodeName}` : ''}`
  return title
}

/** How far ahead of the viewer the picture is ready, and whether the server keeps up. */
function readiness(s: NowPlayingSession): { text: string; tone: string } | null {
  if (s.method === 'direct') return null
  const c = s.counters
  const ready = Math.floor(c.readyAhead)
  const speed = c.speed ? ` · ${c.speed.toFixed(1)}× real time` : ''
  if (ready < 6 && c.runsWorking > 0) return { text: `${ready} s ready, catching up${speed}`, tone: 'bg-destructive/15 text-destructive' }
  if (ready < 6) return { text: `${ready} s ready`, tone: 'bg-amber-500/15 text-amber-600 dark:text-amber-400' }
  return { text: `${formatDuration(ready)} ready${speed}`, tone: 'bg-emerald-500/15 text-emerald-600 dark:text-emerald-400' }
}

function LoadLine({ load }: { load: StreamingLoad }) {
  const pct = load.budget > 0 ? Math.min(100, Math.round((load.working / load.budget) * 100)) : 0
  return (
    <div className="mb-4 text-sm">
      <div className="flex justify-between text-muted-foreground">
        <span>Conversion work now</span>
        <span className="tabular-nums">
          {load.working.toFixed(1)} of {load.budget} at 1080p · sessions playing count for {load.inUse.toFixed(1)} of {load.admitting}
        </span>
      </div>
      <div className="mt-1.5 h-1.5 overflow-hidden rounded-full bg-muted">
        <div className={`h-full rounded-full ${pct >= 100 ? 'bg-destructive' : 'bg-primary'}`} style={{ width: `${pct}%` }} />
      </div>
    </div>
  )
}

/** Who is watching what, how it is sent, and whether the server keeps up. */
export function NowPlaying() {
  const { data } = useQuery({ queryKey: ['play-sessions'], queryFn: api.playSessions, refetchInterval: 3000, retry: false })
  const sessions = data?.sessions ?? []
  if (sessions.length === 0) return null
  return (
    <Card className="mb-6 bg-card/60 backdrop-blur">
      <CardHeader>
        <CardTitle>Now playing</CardTitle>
        <CardDescription>Who is watching, how each stream is sent, and how far ahead it is ready.</CardDescription>
      </CardHeader>
      <CardContent>
        {data?.load && <LoadLine load={data.load} />}
        <ul className="divide-y divide-border/60">
          {sessions.map((s) => {
            const ready = readiness(s)
            const why = reasonWords(s.reasons)
            const pct = s.duration > 0 ? Math.min(100, (s.position / s.duration) * 100) : 0
            return (
              <li key={s.sessionId} className="flex items-start gap-3 py-3 text-sm">
                <MonitorPlayIcon className="mt-0.5 size-4 shrink-0 text-primary" />
                <div className="min-w-0 flex-1">
                  <p className="truncate font-medium">
                    {s.titleId ? (
                      <Link to={`/titles/${s.titleId}`} className="hover:underline">
                        {what(s)}
                      </Link>
                    ) : (
                      what(s)
                    )}
                  </p>
                  <p className="truncate text-xs text-muted-foreground">
                    {s.userName ?? `User ${s.userId}`} · {METHOD[s.method]}
                    {s.hardware ? ` ${HARDWARE[s.hardware] ?? s.hardware}` : ''}
                    {why ? `: ${why}` : ''}
                  </p>
                  <div className="mt-1.5 flex items-center gap-2">
                    <div className="h-1 flex-1 overflow-hidden rounded-full bg-muted">
                      <div className="h-full rounded-full bg-primary" style={{ width: `${pct}%` }} />
                    </div>
                    <span className="shrink-0 text-xs text-muted-foreground tabular-nums">
                      {clock(s.position)} / {clock(s.duration)}
                    </span>
                  </div>
                </div>
                {ready && (
                  <Badge variant="secondary" className={`hidden shrink-0 sm:inline-flex ${ready.tone}`}>
                    {ready.text}
                  </Badge>
                )}
              </li>
            )
          })}
        </ul>
      </CardContent>
    </Card>
  )
}
