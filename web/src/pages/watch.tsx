// The player: plays an item through the server's session API (docs/streaming/api.md). hls.js in
// Chrome, Edge and Firefox; Safari's own HLS; the file itself when the browser plays it as it is.

import { useQueryClient } from '@tanstack/react-query'
import Hls from 'hls.js'
import { ArrowLeftIcon, AudioLinesIcon, CaptionsIcon, InfoIcon, Loader2Icon, MaximizeIcon, MinimizeIcon, SettingsIcon } from 'lucide-react'
import { type RefObject, useCallback, useEffect, useRef, useState } from 'react'
import { useNavigate, useParams, useSearchParams } from 'react-router-dom'

import { Button } from '@/components/ui/button'
import { DropdownMenu, DropdownMenuContent, DropdownMenuGroup, DropdownMenuItem, DropdownMenuLabel, DropdownMenuTrigger } from '@/components/ui/dropdown-menu'
import { ApiError, api, type PlayFailure, type PlaySession, type PlayTrack } from '@/lib/api'
import { reasonWords } from '@/lib/play-reasons'
import { playbackProfile } from '@/lib/playback-profile'
import { serverBase, serverUrl } from '@/lib/server'
import { drawSubtitles } from '@/lib/subtitle-renderers'

const QUALITIES = [
  { value: 'auto', label: 'Best (original when it plays)' },
  { value: '2160p', label: '4K (2160p)' },
  { value: '1440p', label: '1440p' },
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

function isClientStyledOrImage(codec: string): boolean {
  const lower = codec.toLowerCase()
  return lower === 'ass' || lower === 'ssa' || lower === 'pgs' || lower === 'hdmv_pgs_subtitle'
}

/** Pictures of DVD and broadcast subtitles: the server can only draw them into the picture. */
function mustBeBurned(codec: string): boolean {
  return ['dvd_subtitle', 'dvb_subtitle', 'vobsub', 'dvb'].includes(codec.toLowerCase())
}

function sameLang(a: string | null | undefined, b: string | null | undefined): boolean {
  if (!a || !b) return false
  const norm = (s: string) => s.toLowerCase().split(/[-_]/)[0].slice(0, 2)
  return norm(a) === norm(b)
}

function switchNativeAudioTrack(el: HTMLVideoElement | null, indexInList: number): boolean {
  const nativeTracks = (el as unknown as { audioTracks?: { length: number; [i: number]: { enabled: boolean } } } | null)?.audioTracks
  if (!nativeTracks || nativeTracks.length <= 1 || indexInList < 0 || indexInList >= nativeTracks.length) return false
  for (let i = 0; i < nativeTracks.length; i++) nativeTracks[i].enabled = i === indexInList
  return true
}

export function WatchPage() {
  const { itemId } = useParams()
  const [search] = useSearchParams()
  const id = Number(itemId)
  const title = search.get('name') ?? ''
  const fromStart = search.get('from') === 'start'
  const t = Number(search.get('t'))
  const initialStart = fromStart ? 0 : Number.isFinite(t) && t > 0 ? t : undefined
  // This element is what goes full screen. It stays while the next episode takes the place of the
  // one before, so full screen stays too.
  const container = useRef<HTMLDivElement>(null)
  return (
    <div ref={container} className="fixed inset-0 z-50 bg-black text-white">
      <WatchPlayer key={`${id}:${fromStart ? 'start' : ''}`} id={id} title={title} initialStart={initialStart} container={container} />
    </div>
  )
}

function WatchPlayer({
  id,
  title,
  initialStart,
  container,
}: {
  id: number
  title: string
  initialStart: number | undefined
  container: RefObject<HTMLDivElement | null>
}) {
  const navigate = useNavigate()
  const queryClient = useQueryClient()
  const video = useRef<HTMLVideoElement>(null)
  const hls = useRef<Hls | null>(null)
  const autoForcedChecked = useRef(false)
  const [session, setSession] = useState<PlaySession | null>(null)
  const [error, setError] = useState<string | null>(null)
  const [busy, setBusy] = useState(false)
  const [fullscreenRoot, setFullscreenRoot] = useState<HTMLElement | null>(() => (document.fullscreenElement as HTMLElement | null) ?? null)
  const fullscreen = fullscreenRoot !== null
  const [controlsShown, setControlsShown] = useState(true)
  const hideControlsTimer = useRef<number | null>(null)
  const [choice, setChoice] = useState<{ quality: string; audio?: number; subtitle?: number | null; start?: number; previous?: PlayFailure }>(() => ({
    quality: 'auto',
    start: initialStart,
  }))
  const [activeAudioIndex, setActiveAudioIndex] = useState<number | null>(null)
  const [activeSubIndex, setActiveSubIndex] = useState<number | null>(null)
  const [info, setInfo] = useState(false)
  const stalls = useRef({ count: 0, ms: 0, since: 0 })
  /** The session that plays now. Null while one is ended and the next is on its way: nothing is reported then. */
  const live = useRef<string | null>(null)

  const invalidatePlaybackQueries = useCallback(() => {
    for (const queryKey of [['watch-home'], ['home'], ['title-play'], ['play-position'], ['watched'], ['title']]) {
      void queryClient.invalidateQueries({ queryKey })
    }
  }, [queryClient])

  const revealControls = useCallback(() => {
    setControlsShown(true)
    if (hideControlsTimer.current !== null) window.clearTimeout(hideControlsTimer.current)
    hideControlsTimer.current = window.setTimeout(() => {
      if (video.current && !video.current.paused) setControlsShown(false)
    }, 3000)
  }, [])

  useEffect(() => {
    const onFs = () => setFullscreenRoot((document.fullscreenElement as HTMLElement | null) ?? null)
    document.addEventListener('fullscreenchange', onFs)
    return () => {
      document.removeEventListener('fullscreenchange', onFs)
      if (hideControlsTimer.current !== null) window.clearTimeout(hideControlsTimer.current)
    }
  }, [])

  // Start (and start again when a choice needs another stream).
  useEffect(() => {
    let alive = true
    let current: PlaySession | null = null
    let endedSent = false
    let onMediaError: (() => void) | null = null
    const element = video.current
    if (!element || !Number.isFinite(id)) return
    ;(async () => {
      try {
        const profile = await playbackProfile()
        const started = await api.playStart({
          itemId: id,
          start: choice.start,
          quality: choice.quality,
          audioTrack: choice.audio,
          subtitleTrack: choice.subtitle ?? undefined,
          profile,
          previous: choice.previous,
        })
        if (!alive) {
          void api.playEnd(started.sessionId).catch(() => {})
          return
        }
        current = started
        live.current = started.sessionId
        setError(null)
        setBusy(false)
        setSession(started)
        setActiveAudioIndex(choice.audio ?? started.audio?.index ?? started.tracks.audio[0]?.index ?? null)
        setActiveSubIndex(choice.subtitle === null ? null : (started.subtitle?.index ?? choice.subtitle ?? null))

        // Auto-select a forced subtitle matching the active audio language once if the viewer hasn't chosen one.
        if (!autoForcedChecked.current && choice.subtitle === undefined && !started.subtitle) {
          autoForcedChecked.current = true
          const audioLang = started.tracks.audio.find((a) => a.index === (choice.audio ?? started.audio?.index))?.language ?? started.tracks.audio[0]?.language
          // Only one the player can show: a track that must be drawn into the picture would turn a
          // file that plays as it is into a conversion nobody asked for.
          const forced = started.tracks.subtitles.find((s) => s.forced && sameLang(s.language, audioLang) && !mustBeBurned(s.codec))
          if (forced) {
            setChoice((c) => ({ ...c, subtitle: forced.index, start: started.start }))
            return
          }
        }
        autoForcedChecked.current = true

        // Playing failed: say so to the server, which picks another way, and go on from here. A lost
        // connection gets one more try the same way; the server ends the rest when none is left.
        const fail = (failed: PlayFailure['failed'], detail: string) => {
          if (!alive || live.current !== started.sessionId) return
          const again = choice.previous?.failed === 'network' && failed === 'network' && element.currentTime - (choice.start ?? 0) < 30
          if (again) {
            setError(`The stream stopped: ${detail}.`)
            return
          }
          live.current = null
          setChoice((c) => ({ ...c, start: element.currentTime || started.start, previous: { sessionId: started.sessionId, failed, detail } }))
        }
        if (started.urls.hls && Hls.isSupported()) {
          const player = new Hls({ startPosition: started.start, maxBufferLength: 60 })
          hls.current = player
          player.loadSource(serverUrl(started.urls.hls))
          player.attachMedia(element)
          let repaired = false
          player.on(Hls.Events.ERROR, (_e, data) => {
            if (!data.fatal) return
            if (data.type === Hls.ErrorTypes.MEDIA_ERROR && !repaired) {
              // hls.js's own repair first: it is quicker than a new stream.
              repaired = true
              player.recoverMediaError()
              return
            }
            // 409: the server gave up on this size (it cannot make it fast enough), so a smaller one.
            if (data.response?.code === 409) fail('stalled', data.details)
            else fail(data.type === Hls.ErrorTypes.NETWORK_ERROR ? 'network' : 'decode', data.details)
          })
        } else {
          const mediaUrl = serverUrl((started.urls.hls ?? started.urls.file) as string)
          const applySeek = () => {
            if (started.start > 0 && Math.abs(element.currentTime - started.start) > 1) {
              try {
                element.currentTime = started.start
              } catch {
                // Ignore if seekable range is not ready yet.
              }
            }
          }
          element.addEventListener('loadedmetadata', applySeek, { once: true })
          onMediaError = () => {
            const code = element.error?.code
            const kind = code === MediaError.MEDIA_ERR_NETWORK ? 'network' : code === MediaError.MEDIA_ERR_DECODE ? 'decode' : 'open'
            fail(kind, element.error?.message || kind)
          }
          element.addEventListener('error', onMediaError)
          element.src = mediaUrl
          if (element.readyState >= 1) applySeek()
        }
        await element.play().catch(() => {})
      } catch (e) {
        if (!alive) return
        setError(e instanceof Error ? e.message : String(e))
        setBusy(e instanceof ApiError && e.code === 'server_busy')
      }
    })()

    const flushOnLeave = () => {
      if (!current || endedSent) return
      endedSent = true
      const position = element.currentTime
      const moved = position > 0 && Math.abs(position - current.start) > 1
      const url = `${serverBase()}/api/v1/play/sessions/${encodeURIComponent(current.sessionId)}${moved ? `?position=${position}` : ''}`
      void fetch(url, { method: 'DELETE', credentials: 'same-origin', keepalive: true }).catch(() => {})
    }
    // The browser may show this page again as it was left; its session has ended by then.
    const cameBack = (event: PageTransitionEvent) => {
      if (event.persisted) setChoice((c) => ({ ...c, start: element.currentTime || c.start }))
    }
    window.addEventListener('pageshow', cameBack)
    window.addEventListener('pagehide', flushOnLeave)

    return () => {
      alive = false
      live.current = null
      window.removeEventListener('pagehide', flushOnLeave)
      window.removeEventListener('pageshow', cameBack)
      const position = element.currentTime
      if (onMediaError) element.removeEventListener('error', onMediaError)
      hls.current?.destroy()
      hls.current = null
      if (current && !endedSent) {
        endedSent = true
        void api
          .playEnd(current.sessionId, position > 0 && Math.abs(position - current.start) > 1 ? position : undefined)
          .then(() => invalidatePlaybackQueries())
          .catch(() => {})
      }
    }
  }, [id, choice, invalidatePlaybackQueries])

  // Progress every 10 seconds while playing, and a 45-second heartbeat while paused.
  const report = useCallback(
    (state: string, paused?: boolean) => {
      const element = video.current
      if (!session || !element || live.current !== session.sessionId) return
      void api
        .playProgress(session.sessionId, {
          position: element.currentTime,
          state,
          paused,
          stalls: stalls.current.count,
          stallMs: Math.round(stalls.current.ms),
        })
        .then((res) => {
          if (res.watched) invalidatePlaybackQueries()
        })
        .catch((e) => {
          // The session ended during a long pause: go on in a new one from the same place.
          if (state === 'playing' && live.current === session.sessionId && e instanceof ApiError && e.status === 404) {
            live.current = null
            setError(null)
            setChoice((c) => ({ ...c, start: element.currentTime }))
          }
        })
    },
    [session, invalidatePlaybackQueries],
  )

  useEffect(() => {
    let pausedTicks = 0
    const timer = window.setInterval(() => {
      const el = video.current
      if (!el) return
      if (!el.paused && !el.ended) {
        pausedTicks = 0
        report('playing', false)
      } else if (el.paused && !el.ended) {
        pausedTicks += 1
        if (pausedTicks >= 4) {
          pausedTicks = 0
          report('paused', true)
        }
      }
    }, 10_000)
    return () => window.clearInterval(timer)
  }, [report])

  const toggleFullscreen = useCallback(() => {
    const target = container.current
    if (!target) return
    if (document.fullscreenElement) {
      void document.exitFullscreen().catch(() => {})
    } else if (typeof target.requestFullscreen === 'function') {
      void target.requestFullscreen().catch(() => {})
    } else {
      // An iPhone shows only the video itself in full screen.
      ;(video.current as unknown as { webkitEnterFullscreen?: () => void } | null)?.webkitEnterFullscreen?.()
    }
  }, [container])

  // Keys: space or K, arrows, F, M. Ignore modified keys and interactive/editable controls.
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      const element = video.current
      if (!element || event.metaKey || event.ctrlKey || event.altKey) return
      const target = event.target as HTMLElement | null
      if (
        target &&
        (target instanceof HTMLInputElement ||
          target instanceof HTMLTextAreaElement ||
          target instanceof HTMLSelectElement ||
          target.isContentEditable ||
          target.closest('[role="menu"]'))
      ) {
        return
      }
      const key = event.key.toLowerCase()
      if (event.key === ' ' || key === 'k') {
        if (target instanceof HTMLButtonElement && event.key === ' ') return
        event.preventDefault()
        if (element.paused) void element.play()
        else element.pause()
      } else if (event.key === 'ArrowRight') {
        event.preventDefault()
        element.currentTime = Math.min(element.duration || Infinity, element.currentTime + 10)
      } else if (event.key === 'ArrowLeft') {
        event.preventDefault()
        element.currentTime = Math.max(0, element.currentTime - 10)
      } else if (key === 'f') {
        event.preventDefault()
        toggleFullscreen()
      } else if (key === 'm') {
        event.preventDefault()
        element.muted = !element.muted
      }
    }
    window.addEventListener('keydown', onKey)
    return () => window.removeEventListener('keydown', onKey)
  }, [toggleFullscreen])

  // A subtitle the page draws itself (ASS, PGS), or a converted one shown from the stream.
  useEffect(() => {
    const element = video.current
    const player = hls.current
    const plan = session?.subtitle
    if (!element || !session) return
    if (!plan || choice.subtitle === null) {
      if (player) {
        player.subtitleTrack = -1
        player.subtitleDisplay = false
      }
      return
    }
    if (plan.action === 'client' && session.urls.subtitle && (plan.codec === 'ass' || plan.codec === 'pgs')) {
      if (player) {
        player.subtitleTrack = -1
        player.subtitleDisplay = false
      }
      let undo: (() => void) | null = null
      let alive = true
      const fonts = session.urls.fonts?.map(serverUrl)
      void drawSubtitles(element, plan.codec, serverUrl(session.urls.subtitle), fonts).then((u) => {
        if (alive) undo = u
        else u()
      })
      return () => {
        alive = false
        undo?.()
      }
    }
    if (plan.action === 'convert') {
      if (!player) return
      const pick = () => {
        const n = player.subtitleTracks.findIndex((t) => t.url.includes(`/s/${plan.index}/`))
        if (n >= 0) {
          player.subtitleTrack = n
          player.subtitleDisplay = true
        }
      }
      // While it starts, hls.js looks at the video's own track, finds it off, and switches its
      // choice off too. For that moment the choice is made again; later, off means the viewer's off.
      let settled = false
      const timer = window.setTimeout(() => {
        settled = true
      }, 5000)
      const keep = () => {
        if (!settled && player.subtitleTrack < 0) pick()
      }
      pick()
      player.on(Hls.Events.SUBTITLE_TRACKS_UPDATED, pick)
      player.on(Hls.Events.SUBTITLE_TRACK_SWITCH, keep)
      player.on(Hls.Events.FRAG_BUFFERED, keep)
      return () => {
        window.clearTimeout(timer)
        player.off(Hls.Events.SUBTITLE_TRACKS_UPDATED, pick)
        player.off(Hls.Events.SUBTITLE_TRACK_SWITCH, keep)
        player.off(Hls.Events.FRAG_BUFFERED, keep)
      }
    }
  }, [session, choice.subtitle])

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
    setError(null)
    setBusy(false)
    setChoice((c) => ({ ...c, ...change, start: video.current?.currentTime ?? c.start }))
  }

  const pickAudio = (track: PlayTrack) => {
    setActiveAudioIndex(track.index)
    const player = hls.current
    const n = player?.audioTracks.findIndex((t) => t.url.includes(`/a/${track.index}/`)) ?? -1
    if (player && n >= 0) {
      player.audioTrack = n
      return
    }
    if (!player && switchNativeAudioTrack(video.current, session?.tracks.audio.findIndex((t) => t.index === track.index) ?? -1)) {
      return
    }
    restartWith({ audio: track.index })
  }

  const pickSubtitle = (track: PlayTrack | null) => {
    const player = hls.current
    if (!track) {
      setActiveSubIndex(null)
      if (player) {
        player.subtitleTrack = -1
        player.subtitleDisplay = false
      }
      if (session?.subtitle) restartWith({ subtitle: null })
      return
    }
    setActiveSubIndex(track.index)
    // Styled ASS/SSA and image PGS tracks must go through the session planner (`JASSUB` / `libpgs`),
    // not the lossy HLS WebVTT rendition.
    if (!isClientStyledOrImage(track.codec)) {
      const n = player?.subtitleTracks.findIndex((t) => t.url.includes(`/s/${track.index}/`)) ?? -1
      if (player && n >= 0 && session?.subtitle?.action !== 'client') {
        player.subtitleTrack = n
        player.subtitleDisplay = true
        return
      }
    }
    restartWith({ subtitle: track.index })
  }

  const portalContainer = fullscreenRoot ?? undefined

  return (
    <div onMouseMove={revealControls} onTouchStart={revealControls} className="absolute inset-0 flex flex-col">
      <div
        className={`${fullscreen ? 'absolute inset-x-0 top-0 z-10' : ''} flex items-center gap-2 bg-gradient-to-b from-black/80 to-transparent p-3 transition-opacity duration-300 ${
          controlsShown ? 'opacity-100' : 'pointer-events-none opacity-0'
        }`}
      >
        <Button variant="ghost" size="icon" className="text-white hover:bg-white/10" aria-label="Back" onClick={() => navigate(-1)}>
          <ArrowLeftIcon />
        </Button>
        <p className="min-w-0 flex-1 truncate font-medium">{title}</p>
        {session && session.tracks.audio.length > 1 && (
          <DropdownMenu>
            <DropdownMenuTrigger render={<Button variant="ghost" size="icon" className="text-white hover:bg-white/10" aria-label="Sound" />}>
              <AudioLinesIcon />
            </DropdownMenuTrigger>
            <DropdownMenuContent align="end" container={portalContainer}>
              <DropdownMenuGroup>
                <DropdownMenuLabel>Sound</DropdownMenuLabel>
                {session.tracks.audio.map((t) => (
                  <DropdownMenuItem key={t.index} onClick={() => pickAudio(t)}>
                    {trackName(t)}
                    {activeAudioIndex === t.index ? ' ✓' : ''}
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
            <DropdownMenuContent align="end" container={portalContainer}>
              <DropdownMenuGroup>
                <DropdownMenuLabel>Subtitles</DropdownMenuLabel>
                <DropdownMenuItem onClick={() => pickSubtitle(null)}>Off{activeSubIndex === null ? ' ✓' : ''}</DropdownMenuItem>
                {session.tracks.subtitles.map((t) => (
                  <DropdownMenuItem key={t.index} onClick={() => pickSubtitle(t)}>
                    {trackName(t)}
                    {t.forced ? ' · forced' : ''}
                    {activeSubIndex === t.index ? ' ✓' : ''}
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
          <DropdownMenuContent align="end" container={portalContainer}>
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
        <Button
          variant="ghost"
          size="icon"
          className="text-white hover:bg-white/10"
          aria-label={fullscreen ? 'Exit full screen' : 'Full screen'}
          onClick={toggleFullscreen}
        >
          {fullscreen ? <MinimizeIcon /> : <MaximizeIcon />}
        </Button>
      </div>
      <div className="relative flex min-h-0 flex-1 items-center justify-center">
        <video
          ref={video}
          className="max-h-full max-w-full"
          controls
          playsInline
          autoPlay
          onPlay={() => {
            revealControls()
            report('playing', false)
          }}
          onPause={(e) => {
            setControlsShown(true)
            if (!e.currentTarget.ended) report('paused', true)
          }}
          onTimeUpdate={(e) => {
            const v = e.currentTarget
            if (v.duration > 0) setRemaining(v.duration - v.currentTime)
          }}
          onEnded={() => {
            report('ended', false)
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
          {session?.method === 'direct' && session.subtitle?.action === 'convert' && session.urls.subtitle && (
            <track kind="subtitles" src={serverUrl(session.urls.subtitle)} default />
          )}
        </video>
        {!session && !error && <Loader2Icon className="absolute size-10 animate-spin text-white/70" />}
        {error && (
          <div className="absolute flex max-w-md flex-col items-center gap-3 rounded-lg bg-black/80 p-4 text-center text-sm">
            <p>{busy ? 'The server is converting as many streams as it can. Try again when someone stops watching.' : error}</p>
            {busy && (
              <Button
                size="sm"
                variant="secondary"
                onClick={() => {
                  setError(null)
                  setBusy(false)
                  setChoice((c) => ({ ...c }))
                }}
              >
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
