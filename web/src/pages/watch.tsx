// The player: plays an item through the server's session API (docs/streaming/api.md). hls.js in
// Chrome, Edge and Firefox; Safari's own HLS; the file itself when the browser plays it as it is.

import Hls from 'hls.js'
import { ArrowLeftIcon, AudioLinesIcon, CaptionsIcon, InfoIcon, Loader2Icon, SettingsIcon } from 'lucide-react'
import { useCallback, useEffect, useRef, useState } from 'react'
import { useNavigate, useParams, useSearchParams } from 'react-router-dom'

import { Button } from '@/components/ui/button'
import { DropdownMenu, DropdownMenuContent, DropdownMenuGroup, DropdownMenuItem, DropdownMenuLabel, DropdownMenuTrigger } from '@/components/ui/dropdown-menu'
import { ApiError, api, type PlaySession, type PlayTrack } from '@/lib/api'
import { reasonWords } from '@/lib/play-reasons'
import { playbackProfile } from '@/lib/playback-profile'
import { serverUrl } from '@/lib/server'
import { drawSubtitles } from '@/lib/subtitle-renderers'

const QUALITIES = [
  { value: 'auto', label: 'Best (original when it plays)' },
  { value: '1080p', label: '1080p' },
  { value: '720p', label: '720p' },
  { value: '480p', label: '480p' },
]

function trackName(t: PlayTrack): string {
  const parts = [t.title ?? t.language ?? `Track ${t.index}`]
  if (t.title && t.language) parts.push(t.language)
  if (t.channels) parts.push(t.channels > 2 ? `${t.channels - 1}.1` : t.channels === 1 ? 'mono' : 'stereo')
  if (t.atmos) parts.push('Atmos')
  return parts.join(' · ')
}

function describe(s: PlaySession): string {
  if (s.method === 'direct') return 'Playing the file as it is.'
  const what = s.method === 'remux' ? 'Repackaged on the fly' : 'Converted on the fly'
  const why = reasonWords(s.reasons)
  return why ? `${what}: ${why}.` : `${what}.`
}

export function WatchPage() {
  const { itemId } = useParams()
  const [search] = useSearchParams()
  const navigate = useNavigate()
  const video = useRef<HTMLVideoElement>(null)
  const hls = useRef<Hls | null>(null)
  const [session, setSession] = useState<PlaySession | null>(null)
  const [error, setError] = useState<string | null>(null)
  // Turned away because the server converts as much as it can: the viewer may try again.
  const [busy, setBusy] = useState(false)
  const [choice, setChoice] = useState<{ quality: string; audio?: number; subtitle?: number; start?: number }>(() => {
    const t = Number(search.get('t'))
    // ?from=start plays from the beginning even when there is a resume point.
    if (search.get('from') === 'start') return { quality: 'auto', start: 0 }
    return { quality: 'auto', start: Number.isFinite(t) && t > 0 ? t : undefined }
  })
  const [info, setInfo] = useState(false)
  const stalls = useRef({ count: 0, ms: 0, since: 0 })
  const id = Number(itemId)
  const title = search.get('name') ?? ''

  // Start (and start again when a choice needs another stream).
  useEffect(() => {
    let alive = true
    let current: PlaySession | null = null
    const element = video.current
    if (!element || !Number.isFinite(id)) return
    setError(null)
    setBusy(false)
    ;(async () => {
      try {
        const profile = await playbackProfile()
        const started = await api.playStart({
          itemId: id,
          start: choice.start,
          quality: choice.quality,
          audioTrack: choice.audio,
          subtitleTrack: choice.subtitle,
          profile,
        })
        if (!alive) {
          void api.playEnd(started.sessionId).catch(() => {})
          return
        }
        current = started
        setSession(started)
        if (started.urls.hls && Hls.isSupported()) {
          const player = new Hls({ startPosition: started.start, maxBufferLength: 60 })
          hls.current = player
          player.loadSource(serverUrl(started.urls.hls))
          player.attachMedia(element)
          player.on(Hls.Events.ERROR, (_e, data) => {
            if (data.fatal) setError(`The stream stopped: ${data.details}.`)
          })
        } else {
          element.src = serverUrl((started.urls.hls ?? started.urls.file) as string)
          element.currentTime = started.start
        }
        await element.play().catch(() => {})
      } catch (e) {
        if (!alive) return
        setError(e instanceof Error ? e.message : String(e))
        setBusy(e instanceof ApiError && e.code === 'server_busy')
      }
    })()
    return () => {
      alive = false
      // Read where playing stopped before hls.js lets go of the video: after that it reads 0, and
      // that 0 replaced the resume point. Nothing played (still at the start it was given): keep it.
      const position = element.currentTime
      hls.current?.destroy()
      hls.current = null
      if (current) {
        if (position > 0 && Math.abs(position - current.start) > 1) {
          void api.playProgress(current.sessionId, { position, state: 'stopped' }).catch(() => {})
        }
        void api.playEnd(current.sessionId).catch(() => {})
      }
    }
  }, [id, choice])

  // Progress every 10 seconds and at pause.
  const report = useCallback(
    (state: string) => {
      const element = video.current
      if (!session || !element) return
      void api
        .playProgress(session.sessionId, { position: element.currentTime, state, stalls: stalls.current.count, stallMs: Math.round(stalls.current.ms) })
        .catch(() => {})
    },
    [session],
  )
  useEffect(() => {
    const timer = window.setInterval(() => {
      if (video.current && !video.current.paused) report('playing')
    }, 10_000)
    return () => window.clearInterval(timer)
  }, [report])

  // Keys: space or K, arrows, F, M.
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      const element = video.current
      if (!element || event.target instanceof HTMLInputElement) return
      if (event.key === ' ' || event.key === 'k') {
        event.preventDefault()
        if (element.paused) void element.play()
        else element.pause()
      } else if (event.key === 'ArrowRight') element.currentTime += 10
      else if (event.key === 'ArrowLeft') element.currentTime = Math.max(0, element.currentTime - 10)
      else if (event.key === 'f') void (document.fullscreenElement ? document.exitFullscreen() : element.parentElement?.requestFullscreen())
      else if (event.key === 'm') element.muted = !element.muted
    }
    window.addEventListener('keydown', onKey)
    return () => window.removeEventListener('keydown', onKey)
  }, [])

  // A subtitle the page draws itself (ASS, PGS), or a converted one shown from the stream.
  useEffect(() => {
    const element = video.current
    const plan = session?.subtitle
    if (!element || !session || !plan) return
    if (plan.action === 'client' && session.urls.subtitle && (plan.codec === 'ass' || plan.codec === 'pgs')) {
      let undo: (() => void) | null = null
      let alive = true
      void drawSubtitles(element, plan.codec, serverUrl(session.urls.subtitle)).then((u) => {
        if (alive) undo = u
        else u()
      })
      return () => {
        alive = false
        undo?.()
      }
    }
    if (plan.action === 'convert') {
      const player = hls.current
      if (!player) return
      const pick = () => {
        const n = player.subtitleTracks.findIndex((t) => t.url.includes(`/s/${plan.index}/`))
        if (n >= 0) {
          player.subtitleTrack = n
          player.subtitleDisplay = true
        }
      }
      pick()
      player.on(Hls.Events.SUBTITLE_TRACKS_UPDATED, pick)
      return () => {
        player.off(Hls.Events.SUBTITLE_TRACKS_UPDATED, pick)
      }
    }
  }, [session])

  // Up next: the card shows in the last 30 seconds of an episode; at the end the next one plays.
  const [remaining, setRemaining] = useState<number | null>(null)
  const next = session?.next ?? null
  const series = title.split(' · ')[0]
  const playNext = useCallback(() => {
    if (!next) return
    const label = `S${String(next.seasonNumber ?? 0).padStart(2, '0')}E${String(next.episodeNumber ?? 0).padStart(2, '0')}${next.name ? ` · ${next.name}` : ''}`
    navigate(`/watch/${next.itemId}?name=${encodeURIComponent(`${series} · ${label}`)}`, { replace: true })
  }, [next, series, navigate])

  const restartWith = (change: Partial<typeof choice>) => {
    setChoice((c) => ({ ...c, ...change, start: video.current?.currentTime ?? c.start }))
  }

  const pickAudio = (track: PlayTrack) => {
    // Audio tracks are separate renditions: switched in the player, the video goes on.
    const player = hls.current
    const n = player?.audioTracks.findIndex((t) => t.url.includes(`/a/${track.index}/`)) ?? -1
    if (player && n >= 0) player.audioTrack = n
    else restartWith({ audio: track.index })
  }

  const pickSubtitle = (track: PlayTrack | null) => {
    const player = hls.current
    if (!track) {
      if (player) player.subtitleTrack = -1
      if (choice.subtitle !== undefined) restartWith({ subtitle: undefined })
      return
    }
    const n = player?.subtitleTracks.findIndex((t) => t.url.includes(`/s/${track.index}/`)) ?? -1
    if (player && n >= 0) {
      player.subtitleTrack = n
      player.subtitleDisplay = true
    } else {
      // Not in the stream (a picture subtitle, or direct play): the server decides how it comes.
      restartWith({ subtitle: track.index })
    }
  }

  return (
    <div className="fixed inset-0 z-50 flex flex-col bg-black text-white">
      <div className="flex items-center gap-2 bg-gradient-to-b from-black/80 to-transparent p-3">
        <Button variant="ghost" size="icon" className="text-white hover:bg-white/10" aria-label="Back" onClick={() => navigate(-1)}>
          <ArrowLeftIcon />
        </Button>
        <p className="min-w-0 flex-1 truncate font-medium">{title}</p>
        {session && session.tracks.audio.length > 1 && (
          <DropdownMenu>
            <DropdownMenuTrigger render={<Button variant="ghost" size="icon" className="text-white hover:bg-white/10" aria-label="Sound" />}>
              <AudioLinesIcon />
            </DropdownMenuTrigger>
            <DropdownMenuContent align="end">
              <DropdownMenuGroup>
                <DropdownMenuLabel>Sound</DropdownMenuLabel>
                {session.tracks.audio.map((t) => (
                  <DropdownMenuItem key={t.index} onClick={() => pickAudio(t)}>
                    {trackName(t)}
                  </DropdownMenuItem>
                ))}
              </DropdownMenuGroup>
            </DropdownMenuContent>
          </DropdownMenu>
        )}
        {session && session.tracks.subtitles.length > 0 && (
          <DropdownMenu>
            <DropdownMenuTrigger render={<Button variant="ghost" size="icon" className="text-white hover:bg-white/10" aria-label="Subtitles" />}>
              <CaptionsIcon />
            </DropdownMenuTrigger>
            <DropdownMenuContent align="end">
              <DropdownMenuGroup>
                <DropdownMenuLabel>Subtitles</DropdownMenuLabel>
                <DropdownMenuItem onClick={() => pickSubtitle(null)}>Off</DropdownMenuItem>
                {session.tracks.subtitles.map((t) => (
                  <DropdownMenuItem key={t.index} onClick={() => pickSubtitle(t)}>
                    {trackName(t)}
                    {t.forced ? ' · forced' : ''}
                  </DropdownMenuItem>
                ))}
              </DropdownMenuGroup>
            </DropdownMenuContent>
          </DropdownMenu>
        )}
        <DropdownMenu>
          <DropdownMenuTrigger render={<Button variant="ghost" size="icon" className="text-white hover:bg-white/10" aria-label="Quality" />}>
            <SettingsIcon />
          </DropdownMenuTrigger>
          <DropdownMenuContent align="end">
            <DropdownMenuGroup>
              <DropdownMenuLabel>Quality</DropdownMenuLabel>
              {QUALITIES.map((q) => (
                <DropdownMenuItem key={q.value} onClick={() => restartWith({ quality: q.value })}>
                  {q.label}
                  {choice.quality === q.value ? ' ✓' : ''}
                </DropdownMenuItem>
              ))}
            </DropdownMenuGroup>
          </DropdownMenuContent>
        </DropdownMenu>
        <Button
          variant="ghost"
          size="icon"
          className="text-white hover:bg-white/10"
          aria-label="What the server does"
          aria-pressed={info}
          onClick={() => setInfo((v) => !v)}
        >
          <InfoIcon />
        </Button>
      </div>
      <div className="relative flex min-h-0 flex-1 items-center justify-center">
        <video
          ref={video}
          className="max-h-full max-w-full"
          controls
          playsInline
          autoPlay
          onPause={() => report('paused')}
          onTimeUpdate={(e) => {
            const v = e.currentTarget
            if (v.duration > 0) setRemaining(v.duration - v.currentTime)
          }}
          onEnded={() => {
            report('ended')
            if (next) playNext()
          }}
          onWaiting={() => {
            stalls.current.count += 1
            stalls.current.since = performance.now()
          }}
          onPlaying={() => {
            if (stalls.current.since) stalls.current.ms += performance.now() - stalls.current.since
            stalls.current.since = 0
          }}
        >
          {session?.method === 'direct' && session.urls.subtitle && <track kind="subtitles" src={serverUrl(session.urls.subtitle)} default />}
        </video>
        {!session && !error && <Loader2Icon className="absolute size-10 animate-spin text-white/70" />}
        {error && (
          <div className="absolute flex max-w-md flex-col items-center gap-3 rounded-lg bg-black/80 p-4 text-center text-sm">
            <p>{busy ? 'The server is converting as many streams as it can. Try again when someone stops watching.' : error}</p>
            {busy && (
              <Button size="sm" variant="secondary" onClick={() => setChoice((c) => ({ ...c }))}>
                Try again
              </Button>
            )}
          </div>
        )}
        {next && remaining !== null && remaining < 30 && (
          <div className="absolute right-4 bottom-20 flex max-w-xs items-center gap-3 rounded-lg bg-black/80 p-3 text-sm">
            <div className="min-w-0">
              <p className="text-white/70">Up next</p>
              <p className="truncate font-medium">
                S{String(next.seasonNumber ?? 0).padStart(2, '0')}E{String(next.episodeNumber ?? 0).padStart(2, '0')}
                {next.name ? ` · ${next.name}` : ''}
              </p>
            </div>
            <Button size="sm" onClick={playNext}>
              Play now
            </Button>
          </div>
        )}
        {info && session && (
          <div className="absolute top-3 right-3 max-w-sm space-y-1 rounded-lg bg-black/80 p-4 text-sm">
            <p>{describe(session)}</p>
            {session.video && (
              <p className="text-white/70">
                Picture:{' '}
                {session.video.action === 'copy'
                  ? `${session.video.codec} as it is`
                  : `${session.video.from} to ${session.video.codec} ${session.video.height}p, ${Math.round((session.video.bitrate ?? 0) / 1e5) / 10} Mb/s${session.video.toneMap ? ', HDR made SDR' : ''}`}
              </p>
            )}
            {session.audio && (
              <p className="text-white/70">
                Sound: {session.audio.action === 'copy' ? `${session.audio.codec} as it is` : `${session.audio.from} to ${session.audio.codec}`}
                {session.audio.channels ? `, ${session.audio.channels} channels` : ''}
                {session.audio.atmos ? ', Atmos' : ''}
              </p>
            )}
          </div>
        )}
      </div>
    </div>
  )
}
