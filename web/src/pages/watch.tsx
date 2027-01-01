// The player: plays an item through the server's session API (docs/streaming/api.md). hls.js in
// Chrome, Edge and Firefox; Safari's own HLS; the file itself when the browser plays it as it is.

import { useQueryClient } from '@tanstack/react-query'
import Hls from 'hls.js'
import { ArrowLeftIcon, AudioLinesIcon, CaptionsIcon, InfoIcon, Loader2Icon, SettingsIcon } from 'lucide-react'
import { type RefObject, useCallback, useEffect, useRef, useState } from 'react'
import { useLocation, useNavigate, useParams, useSearchParams } from 'react-router-dom'

import { PlayerBar, type PlayerBarHandle } from '@/components/player-bar'
import { Button } from '@/components/ui/button'
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuGroup,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuRadioGroup,
  DropdownMenuRadioItem,
  DropdownMenuSeparator,
  DropdownMenuSub,
  DropdownMenuSubContent,
  DropdownMenuSubTrigger,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu'
import { useSavePreferences } from '@/hooks/use-preferences'
import { ApiError, api, type PlayFailure, type PlaySession, type PlayTrack } from '@/lib/api'
import { type Failed, failedPiece, GoingOn } from '@/lib/going-on'
import { syncNativeTextTracks } from '@/lib/native-subtitles'
import { reasonWords } from '@/lib/play-reasons'
import { playbackProfile } from '@/lib/playback-profile'
import { serverBase, serverUrl } from '@/lib/server'
import { type Mark, SKIP_CHOICES, SKIP_KINDS, type SkipChoice, type SkipChoices, type SkipKind, Skipper, skippedWords } from '@/lib/skipping'
import { drawSubtitles } from '@/lib/subtitle-renderers'
import { wantedOf } from '@/lib/track-choice'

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

/** What sort of subtitles it is, unless its title says so. */
function kindWords(t: PlayTrack): string {
  if (/sign|forced|sdh|hearing/i.test(t.title ?? '')) return ''
  return t.kind === 'forced' ? ' · signs only' : t.kind === 'hearing_impaired' ? ' · for the hard of hearing' : ''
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

function isPlayerControl(target: EventTarget | null): boolean {
  return target instanceof Element && target.closest('button, a, input, select, [role="menu"], [role="group"], [data-player-overlay]') !== null
}

/** The server itself did not answer: no line, or only what stands before it did. */
function unreachable(e: unknown): boolean {
  return e instanceof ApiError ? e.code === 'unknown' && e.status >= 502 && e.status <= 504 : e instanceof TypeError
}

/** What was skipped by itself, with the way back: a place in this item, or the page of the one before. */
interface Skipped {
  kinds: SkipKind[]
  back: number | string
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
  const location = useLocation()
  const queryClient = useQueryClient()
  const still = useRef<HTMLCanvasElement>(null)
  /** Counts what failed in this play, and where playing is among the parts to skip. */
  const [goingOn] = useState(() => new GoingOn())
  const [skipper] = useState(() => new Skipper())
  const video = useRef<HTMLVideoElement>(null)
  const hls = useRef<Hls | null>(null)
  const bar = useRef<PlayerBarHandle | null>(null)
  const autoForcedChecked = useRef(false)
  /** A stream of this item began: from then on the tracks that play are named, and none means none. */
  const begun = useRef(false)
  const [session, setSession] = useState<PlaySession | null>(null)
  const [error, setError] = useState<string | null>(null)
  const [busy, setBusy] = useState(false)
  /** Another stream is on its way; the last picture stays until it plays. */
  const [loading, setLoading] = useState(true)
  const [said, setSaid] = useState<string | null>(null)
  const [offer, setOffer] = useState<Mark | null>(null)
  const [creditsRun, setCreditsRun] = useState(false)
  const [skipped, setSkipped] = useState<Skipped | null>(() => (location.state as { skipped?: Skipped } | null)?.skipped ?? null)
  const [skipNow, setSkipNow] = useState<SkipChoices>({})
  const savePreferences = useSavePreferences()
  const heldPaused = useRef(false)
  const leaving = useRef(false)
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
  const liveAudioRef = useRef<number | undefined>(undefined)
  const liveSubtitleRef = useRef<number | null | undefined>(undefined)
  const [info, setInfo] = useState(false)
  const [nearEnd, setNearEnd] = useState(false)
  const stalls = useRef({ count: 0, ms: 0, since: 0 })
  /** The session that plays now. Null while one is ended and the next is on its way: nothing is reported then. */
  const live = useRef<string | null>(null)
  /** Goes on with the larger picture the server offers, from the same place. */
  const larger = useRef<(() => void) | null>(null)

  const invalidatePlaybackQueries = useCallback(() => {
    for (const queryKey of [['watch-home'], ['home'], ['title-play'], ['play-position'], ['watched'], ['title']]) {
      void queryClient.invalidateQueries({ queryKey })
    }
  }, [queryClient])

  const revealControls = useCallback(() => {
    setControlsShown(true)
    if (hideControlsTimer.current !== null) window.clearTimeout(hideControlsTimer.current)
    const hide = () => {
      // Not while it is used: a menu is open, or somebody drags along the bar.
      if (document.querySelector('[role="menu"], [data-hold]')) hideControlsTimer.current = window.setTimeout(hide, 1000)
      else if (video.current && !video.current.paused) setControlsShown(false)
    }
    hideControlsTimer.current = window.setTimeout(hide, 3000)
  }, [])
  /** What touched the picture last, and whether the bar was shown then. */
  const touched = useRef({ byFinger: false, shown: true })
  const tapPicture = () => {
    const element = video.current
    if (touched.current.byFinger) {
      if (touched.current.shown && element && !element.paused) setControlsShown(false)
    } else if (element?.paused) void element.play().catch(() => {})
    else element?.pause()
  }

  // Lines of a subtitle the browser draws stand above the bar while it is there.
  useEffect(() => {
    const tracks = video.current?.textTracks
    if (!tracks) return
    const lifted = new Set<VTTCue>()
    const lift = () => {
      for (const track of tracks) {
        for (const cue of track.activeCues ?? []) {
          if (controlsShown && cue instanceof VTTCue && cue.line === 'auto') {
            cue.line = -4
            lifted.add(cue)
          }
        }
      }
    }
    const heard = new Set<TextTrack>()
    const listen = () => {
      for (const track of tracks) {
        if (!heard.has(track)) track.addEventListener('cuechange', lift)
        heard.add(track)
      }
      lift()
    }
    listen()
    tracks.addEventListener('addtrack', listen)
    return () => {
      tracks.removeEventListener('addtrack', listen)
      for (const track of heard) track.removeEventListener('cuechange', lift)
      for (const cue of lifted) cue.line = 'auto'
    }
  }, [controlsShown])

  useEffect(() => {
    const onFs = () => setFullscreenRoot((document.fullscreenElement as HTMLElement | null) ?? null)
    document.addEventListener('fullscreenchange', onFs)
    return () => {
      document.removeEventListener('fullscreenchange', onFs)
      if (hideControlsTimer.current !== null) window.clearTimeout(hideControlsTimer.current)
    }
  }, [])

  /** Keeps the picture that shows now while another stream takes over. */
  const keepPicture = useCallback(() => {
    const [from, to] = [video.current, still.current]
    if (from && to && from.videoWidth > 0 && from.readyState >= 2) {
      to.width = from.videoWidth
      to.height = from.videoHeight
      try {
        to.getContext('2d')?.drawImage(from, 0, 0)
      } catch {
        // Then it is black for a moment.
      }
    }
    setLoading(true)
  }, [])

  const showsPicture = () => {
    if (live.current) setLoading(false)
  }

  // Start (and start again when a choice needs another stream).
  useEffect(() => {
    let alive = true
    let current: PlaySession | null = null
    let endedSent = false
    let onMediaError: (() => void) | null = null
    let onProgress: (() => void) | null = null
    let applySeek: (() => void) | null = null
    let again: number | undefined
    let looks: number | undefined
    const element = video.current
    if (!element || !Number.isFinite(id)) return
    // It did not play: once more from here, or the end with one sentence.
    const goOn = (failed: Failed, previous: PlayFailure | undefined) => {
      const next = goingOn.after(failed)
      if ('end' in next) {
        element.pause()
        setLoading(false)
        setError(next.end)
        return
      }
      if (element.readyState < 3) setLoading(true)
      again = window.setTimeout(() => {
        heldPaused.current = goingOn.begun && element.paused
        // The server ends the one that failed when it gets the next start.
        endedSent = current !== null
        keepPicture()
        setChoice((c) => ({
          ...c,
          audio: liveAudioRef.current ?? c.audio,
          subtitle: liveSubtitleRef.current !== undefined ? liveSubtitleRef.current : c.subtitle,
          start: element.readyState >= 1 ? element.currentTime : (current?.start ?? c.start),
          previous,
        }))
      }, next.wait)
    }
    goingOn.starts()
    ;(async () => {
      try {
        const profile = await playbackProfile()
        const started = await api.playStart({
          itemId: id,
          start: choice.start,
          quality: choice.quality,
          audioTrack: choice.audio,
          subtitleTrack: choice.subtitle ?? undefined,
          remembered: !begun.current && choice.audio === undefined && choice.subtitle === undefined,
          profile,
          previous: choice.previous,
        })
        if (!alive) {
          void api.playEnd(started.sessionId).catch(() => {})
          return
        }
        current = started
        begun.current = true
        live.current = started.sessionId
        stalls.current = { count: 0, ms: 0, since: 0 }
        setNearEnd(false)
        setError(null)
        setBusy(false)
        setSession(started)
        setSaid(started.retry?.message ?? started.choice?.message ?? null)
        const nextAudio = choice.audio ?? started.audio?.index ?? started.tracks.audio[0]?.index ?? null
        const nextSub = choice.subtitle === null ? null : (started.subtitle?.index ?? choice.subtitle ?? null)
        setActiveAudioIndex(nextAudio)
        setActiveSubIndex(nextSub)
        liveAudioRef.current = nextAudio ?? undefined
        liveSubtitleRef.current = choice.subtitle === null ? null : (nextSub ?? undefined)

        // Auto-select a forced subtitle matching the active audio language once if the viewer hasn't chosen one.
        // What was chosen for the show counts, also when that is none.
        if (!autoForcedChecked.current && choice.subtitle === undefined && !started.subtitle && !started.choice?.subtitle) {
          autoForcedChecked.current = true
          const audioLang = started.tracks.audio.find((a) => a.index === (choice.audio ?? started.audio?.index))?.language ?? started.tracks.audio[0]?.language
          // Only one the player can show: a track that must be drawn into the picture would turn a
          // file that plays as it is into a conversion nobody asked for.
          const forced = started.tracks.subtitles.find((s) => s.forced && sameLang(s.language, audioLang) && !mustBeBurned(s.codec))
          if (forced) {
            setChoice((c) => ({ ...c, subtitle: forced.index, start: started.start, previous: undefined }))
            return
          }
        }
        autoForcedChecked.current = true

        // Playing failed: say so to the server, which picks another way, and go on from here.
        const fail = (failed: Failed, detail: string) => {
          if (!alive || live.current !== started.sessionId) return
          live.current = null
          window.clearInterval(looks)
          goOn(failed, { sessionId: started.sessionId, failed, detail })
        }
        larger.current = () => fail('larger', 'offered by the server')
        const didNotPlay = () => (goingOn.begun ? 'decode' : 'open')
        /** What of this stream came: all of the finished pieces, and so much of the one on its way. */
        let finished = 0
        // Picture and sound come at the same time, each in pieces of its own: the newest of each kind.
        const pieces = new Map<string, { stats: { loaded: number } }>()
        looks = window.setInterval(() => {
          const at = element.currentTime
          const failed = goingOn.look({
            position: at,
            still: element.paused || element.ended || (goingOn.begun && element.seeking),
            picture: element.readyState >= 2,
            arrived: [...pieces.values()].reduce((sum, piece) => sum + piece.stats.loaded, finished),
            buffered: Array.from({ length: element.buffered.length }, (_, n) => n).some(
              (n) => element.buffered.start(n) <= at + 0.5 && element.buffered.end(n) > at + 0.5,
            ),
          })
          if (!failed) return
          const words = goingOn.begun ? 'the picture stood still' : 'no picture for 45 seconds'
          fail(failed, failed === 'stalled' && !goingOn.begun ? `${words}, it was still arriving` : words)
        }, 1000)
        if (started.urls.hls && Hls.isSupported()) {
          const player = new Hls({ startPosition: started.start, maxBufferLength: 60 })
          hls.current = player
          player.loadSource(serverUrl(started.urls.hls))
          player.attachMedia(element)
          player.on(Hls.Events.FRAG_LOADING, (_e, { frag }) => {
            finished += pieces.get(frag.type)?.stats.loaded ?? 0
            pieces.set(frag.type, frag)
          })
          let repaired = false
          player.on(Hls.Events.ERROR, (_e, data) => {
            // The server said no to a piece of the film: it will say so again, so nothing is gained by asking.
            const answer = data.frag?.type === 'subtitle' ? undefined : data.response?.code
            if (answer === 409 || answer === 500) {
              fail(failedPiece(answer), `${data.details} ${answer}`)
              return
            }
            if (!data.fatal) return
            if (data.type === Hls.ErrorTypes.MEDIA_ERROR && !repaired) {
              // hls.js's own repair first: it is quicker than a new stream.
              repaired = true
              player.recoverMediaError()
              return
            }
            fail(data.type === Hls.ErrorTypes.NETWORK_ERROR ? failedPiece(data.response?.code) : didNotPlay(), data.details)
          })
        } else {
          const mediaUrl = serverUrl((started.urls.hls ?? started.urls.file) as string)
          applySeek = () => {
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
            const kind = code === MediaError.MEDIA_ERR_NETWORK ? 'network' : didNotPlay()
            fail(kind, element.error?.message || kind)
          }
          element.addEventListener('error', onMediaError)
          // The browser says about three times a second that something came, not how much.
          onProgress = () => {
            finished += 1
          }
          element.addEventListener('progress', onProgress)
          element.src = mediaUrl
          if (element.readyState >= 1) applySeek()
        }
        // Who had paused it finds it paused.
        element.autoplay = !heldPaused.current
        if (!heldPaused.current) await element.play().catch(() => {})
        heldPaused.current = false
      } catch (e) {
        if (!alive) return
        if (unreachable(e)) {
          goOn('network', choice.previous)
          return
        }
        setLoading(false)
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
      if (event.persisted) {
        setChoice((c) => ({
          ...c,
          audio: liveAudioRef.current ?? c.audio,
          subtitle: liveSubtitleRef.current !== undefined ? liveSubtitleRef.current : c.subtitle,
          start: element.readyState >= 1 ? element.currentTime : c.start,
          previous: undefined,
        }))
      }
    }
    window.addEventListener('pageshow', cameBack)
    window.addEventListener('pagehide', flushOnLeave)

    return () => {
      alive = false
      live.current = null
      window.clearTimeout(again)
      window.clearInterval(looks)
      window.removeEventListener('pagehide', flushOnLeave)
      window.removeEventListener('pageshow', cameBack)
      const position = element.currentTime
      if (applySeek) element.removeEventListener('loadedmetadata', applySeek)
      if (onMediaError) element.removeEventListener('error', onMediaError)
      if (onProgress) element.removeEventListener('progress', onProgress)
      hls.current?.destroy()
      hls.current = null
      element.pause()
      element.removeAttribute('src')
      element.load()
      if (current && !endedSent) {
        endedSent = true
        void api
          .playEnd(current.sessionId, position > 0 && Math.abs(position - current.start) > 1 ? position : undefined)
          .then(() => invalidatePlaybackQueries())
          .catch(() => {})
      }
    }
  }, [id, choice, invalidatePlaybackQueries, goingOn, keepPicture])

  // Progress every 10 seconds while playing, and a 45-second heartbeat while paused.
  const report = useCallback(
    async (state: string, paused?: boolean) => {
      const element = video.current
      if (!session || !element || live.current !== session.sessionId) return
      await api
        .playProgress(session.sessionId, {
          position: element.currentTime,
          state,
          paused,
          stalls: stalls.current.count,
          stallMs: Math.round(stalls.current.ms),
          // What hls.js measured while loading; before the first piece it has nothing to say.
          lineBits: hls.current && Number.isFinite(hls.current.bandwidthEstimate) ? Math.round(hls.current.bandwidthEstimate) : undefined,
        })
        .then((res) => {
          if (res.watched) invalidatePlaybackQueries()
          if (res.larger && live.current === session.sessionId) larger.current?.()
        })
        .catch((e) => {
          // The session ended during a long pause: go on in a new one from the same place.
          if (state === 'playing' && live.current === session.sessionId && e instanceof ApiError && e.status === 404) {
            live.current = null
            setError(null)
            setChoice((c) => ({
              ...c,
              audio: liveAudioRef.current ?? c.audio,
              subtitle: liveSubtitleRef.current !== undefined ? liveSubtitleRef.current : c.subtitle,
              start: element.readyState >= 1 ? element.currentTime : c.start,
              previous: undefined,
            }))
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

  // Keys: space or K, left and right to seek, up and down for the sound, F, M. Ignore modified keys and interactive/editable controls.
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      const element = video.current
      if (!element || event.metaKey || event.ctrlKey || event.altKey) return
      const target = event.target as HTMLElement | null
      if (
        target &&
        ((target instanceof HTMLInputElement && !target.dataset.player) ||
          target instanceof HTMLTextAreaElement ||
          target instanceof HTMLSelectElement ||
          target.isContentEditable ||
          target.closest('[role="menu"]'))
      ) {
        return
      }
      // The bar's own sliders have done what an arrow means there.
      if (event.defaultPrevented || (target instanceof HTMLInputElement && event.key.startsWith('Arrow'))) return
      revealControls()
      const key = event.key.toLowerCase()
      if (event.key === ' ' || key === 'k') {
        if (target instanceof HTMLButtonElement && event.key === ' ') return
        event.preventDefault()
        if (element.paused) void element.play().catch(() => {})
        else element.pause()
      } else if (event.key === 'ArrowRight') {
        event.preventDefault()
        bar.current?.step(10)
      } else if (event.key === 'ArrowLeft') {
        event.preventDefault()
        bar.current?.step(-10)
      } else if (event.key === 'ArrowUp' || event.key === 'ArrowDown') {
        event.preventDefault()
        bar.current?.louder(event.key === 'ArrowUp' ? 0.05 : -0.05)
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
  }, [toggleFullscreen, revealControls])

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
      void drawSubtitles(element, plan.codec, serverUrl(session.urls.subtitle), fonts)
        .then((u) => {
          if (alive) undo = u
          else u()
        })
        .catch(() => {
          if (alive) setSaid('Could not display subtitles.')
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

  // Native HLS (Safari) and direct-play WebVTT textTracks synchronization when hls.js is not active.
  useEffect(() => {
    const element = video.current
    if (!element || !session || hls.current) return
    const wanted =
      choice.subtitle === null || session.subtitle?.action === 'client' ? null : activeSubIndex
    const isDirect = session.method === 'direct'
    const sync = () => {
      syncNativeTextTracks(element.textTracks, session.tracks.subtitles, wanted, isDirect)
    }
    sync()
    element.textTracks.addEventListener('addtrack', sync)
    element.addEventListener('loadedmetadata', sync)
    return () => {
      element.textTracks.removeEventListener('addtrack', sync)
      element.removeEventListener('loadedmetadata', sync)
    }
  }, [session, activeSubIndex, choice.subtitle])

  // Up next: the card shows while the credits run, or in the last 30 seconds of an episode; at the end the
  // next one plays.
  const next = session?.next ?? null
  const series = title.split(' · ')[0]
  const playNext = async (credits?: Mark) => {
    if (!next || leaving.current) return
    leaving.current = true
    const sid = session?.sessionId
    live.current = null
    const position = video.current?.currentTime ?? 0
    // In the credits this counts as watched, so it goes out before the session ends; it does not hold anybody up.
    if (sid) {
      const endReport = api
        .playProgress(sid, {
          position,
          state: 'ended',
          paused: false,
          stalls: stalls.current.count,
          stallMs: Math.round(stalls.current.ms),
        })
        .then((res) => {
          if (res.watched) invalidatePlaybackQueries()
        })
        .catch(() => {})
      await Promise.race([endReport, new Promise((done) => window.setTimeout(done, 1000))])
    }
    // Half a second on, so that the way back leads into the credits and not to their beginning.
    const back = `/watch/${id}?name=${encodeURIComponent(title)}&t=${(position + 0.5).toFixed(1)}`
    const state = credits ? { skipped: { kinds: [credits.kind], back } satisfies Skipped } : undefined
    const label = `S${String(next.seasonNumber ?? 0).padStart(2, '0')}E${String(next.episodeNumber ?? 0).padStart(2, '0')}${next.name ? ` · ${next.name}` : ''}`
    navigate(`/watch/${next.itemId}?name=${encodeURIComponent(`${series} · ${label}`)}`, { replace: true, state })
  }

  const skipChoices: SkipChoices = { ...session?.skip, ...skipNow }
  const skip = (mark: Mark, byItself: boolean) => {
    const element = video.current
    if (!element) return
    setOffer(null)
    if (mark.to === null) {
      void playNext(byItself ? mark : undefined)
      return
    }
    skipper.moved(mark.to)
    element.currentTime = mark.to
    // One that follows at once is told with the one before, and the way back leads before both.
    if (byItself) setSkipped((s) => (typeof s?.back === 'number' ? { kinds: [...s.kinds, mark.kind], back: s.back } : { kinds: [mark.kind], back: mark.start }))
  }
  const lookAtMarks = (element: HTMLVideoElement) => {
    // Not before it plays: Safari is at 0 for a moment also when it begins later.
    if (!session || live.current !== session.sessionId || element.seeking || element.played.length === 0) return
    const { jump, offer, upNext } = skipper.look(element.currentTime, session.marks, skipChoices, next !== null)
    setOffer(offer)
    setCreditsRun(upNext)
    if (jump) skip(jump, true)
  }
  const goBack = ({ back }: Skipped) => {
    setSkipped(null)
    if (typeof back === 'string') navigate(back, { replace: true })
    else if (video.current) video.current.currentTime = back
  }
  useEffect(() => {
    if (!skipped || loading) return
    const timer = window.setTimeout(() => setSkipped(null), 5000)
    return () => window.clearTimeout(timer)
  }, [skipped, loading])
  useEffect(() => {
    if (!said) return
    const timer = window.setTimeout(() => setSaid(null), 6000)
    return () => window.clearTimeout(timer)
  }, [said])

  const restartWith = (change: Partial<typeof choice>) => {
    const element = video.current
    // One that never began to play was not paused by anybody.
    if (goingOn.begun) heldPaused.current = Boolean(element?.paused)
    live.current = null
    keepPicture()
    element?.pause()
    setError(null)
    setBusy(false)
    goingOn.anew()
    setChoice((c) => ({
      ...c,
      audio: liveAudioRef.current ?? c.audio,
      subtitle: liveSubtitleRef.current !== undefined ? liveSubtitleRef.current : c.subtitle,
      ...change,
      start: element && element.readyState >= 1 ? element.currentTime : c.start,
      previous: undefined,
    }))
  }

  /** What is picked in the menu holds for the whole show. */
  const keepForShow = (picked: Parameters<typeof api.chooseTracks>[1]) => {
    if (session?.titleId) void api.chooseTracks(session.titleId, picked).catch(() => setSaid('This choice could not be kept for the next episode.'))
  }

  const pickAudio = (track: PlayTrack) => {
    keepForShow({ audio: wantedOf(track) })
    liveAudioRef.current = track.index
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
    keepForShow({ subtitle: track ? wantedOf(track) : 'off' })
    if (!track) {
      liveSubtitleRef.current = null
      setActiveSubIndex(null)
      if (player) {
        player.subtitleTrack = -1
        player.subtitleDisplay = false
      } else {
        syncNativeTextTracks(video.current?.textTracks, session?.tracks.subtitles ?? [], null, session?.method === 'direct')
      }
      if (session?.subtitle) restartWith({ subtitle: null })
      return
    }
    liveSubtitleRef.current = track.index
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
      if (!player && session?.urls.hls && session.subtitle?.action !== 'client') {
        if (syncNativeTextTracks(video.current?.textTracks, session.tracks.subtitles, track.index, false)) {
          return
        }
      }
    }
    restartWith({ subtitle: track.index })
  }

  const portalContainer = fullscreenRoot ?? undefined
  const upNext = next !== null && (creditsRun || nearEnd)

  return (
    <div
      // A finger's tap comes as a move of a mouse too, which would show the bar it has just hidden.
      onPointerMove={(e) => e.pointerType === 'mouse' && revealControls()}
      onTouchStart={revealControls}
      onPointerDown={(e) => {
        if (isPlayerControl(e.target)) return
        touched.current = { byFinger: e.pointerType !== 'mouse', shown: controlsShown }
      }}
      onClick={(e) => {
        if (isPlayerControl(e.target)) return
        tapPicture()
      }}
      onDoubleClick={(e) => {
        if (isPlayerControl(e.target)) return
        if (!touched.current.byFinger) toggleFullscreen()
      }}
      className={`absolute inset-0 flex flex-col ${controlsShown ? '' : 'cursor-none'}`}
    >
      <div
        data-player-overlay
        onFocus={revealControls}
        className={`${fullscreen ? 'absolute inset-x-0 top-0 z-20' : ''} flex items-center gap-2 bg-gradient-to-b from-black/80 to-transparent p-3 transition-opacity duration-300 ${
          controlsShown ? 'opacity-100' : 'pointer-events-none opacity-0'
        }`}
      >
        <Button
          variant="ghost"
          size="icon"
          className="text-white hover:bg-white/10"
          aria-label="Back"
          onClick={() => {
            const idx = (window.history.state as { idx?: number } | null)?.idx
            if (typeof idx === 'number' && idx > 0) navigate(-1)
            else navigate('/', { replace: true })
          }}
        >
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
                    {kindWords(t)}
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
          <DropdownMenuContent align="end" className="w-60" container={portalContainer}>
            <DropdownMenuGroup>
              <DropdownMenuLabel>Quality</DropdownMenuLabel>
              {QUALITIES.map((q) => (
                <DropdownMenuItem key={q.value} onClick={() => restartWith({ quality: q.value })}>
                  {q.label}
                  {choice.quality === q.value ? ' ✓' : ''}
                </DropdownMenuItem>
              ))}
            </DropdownMenuGroup>
            <DropdownMenuSeparator />
            <DropdownMenuGroup>
              <DropdownMenuLabel>Skipping</DropdownMenuLabel>
              {SKIP_KINDS.map(({ kind, name }) => (
                <DropdownMenuSub key={kind}>
                  <DropdownMenuSubTrigger>
                    {name}
                    <span className="flex-1 pl-4 text-right text-muted-foreground">{SKIP_CHOICES.find((c) => c.value === skipChoices[kind])?.name ?? 'Ask'}</span>
                  </DropdownMenuSubTrigger>
                  <DropdownMenuSubContent container={portalContainer}>
                    <DropdownMenuRadioGroup
                      value={skipChoices[kind] ?? 'ask'}
                      onValueChange={(value: SkipChoice) => {
                        setSkipNow((s) => ({ ...s, [kind]: value }))
                        savePreferences.mutate({ skip: { [kind]: value } })
                      }}
                    >
                      {SKIP_CHOICES.map((c) => (
                        <DropdownMenuRadioItem key={c.value} value={c.value}>
                          {c.name}
                        </DropdownMenuRadioItem>
                      ))}
                    </DropdownMenuRadioGroup>
                  </DropdownMenuSubContent>
                </DropdownMenuSub>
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
          playsInline
          autoPlay
          onPlay={() => {
            revealControls()
            void report('playing', false)
          }}
          onPause={(e) => {
            setControlsShown(true)
            if (!e.currentTarget.ended) void report('paused', true)
          }}
          onCanPlay={showsPicture}
          onTimeUpdate={(e) => {
            const v = e.currentTarget
            const total = Number.isFinite(v.duration) && v.duration > 0 ? v.duration : (session?.duration ?? 0)
            setNearEnd(total > 0 && total - v.currentTime < 30)
            lookAtMarks(v)
          }}
          onEnded={() => {
            if (next) void playNext()
            else void report('ended', false)
          }}
          onWaiting={() => {
            stalls.current.count += 1
            stalls.current.since = performance.now()
          }}
          onPlaying={() => {
            showsPicture()
            if (stalls.current.since) stalls.current.ms += performance.now() - stalls.current.since
            stalls.current.since = 0
          }}
        >
          {session?.method === 'direct' && session.subtitle?.action === 'convert' && session.urls.subtitle && (
            <track key={session.urls.subtitle} kind="subtitles" src={serverUrl(session.urls.subtitle)} default />
          )}
        </video>
        <canvas ref={still} aria-hidden className={`pointer-events-none absolute max-h-full max-w-full ${session && loading ? '' : 'invisible'}`} />
        {loading && !error && <Loader2Icon className="absolute z-10 size-10 animate-spin text-white/70" aria-label="Loading" />}
        {said && !error && (
          <p role="status" className="pointer-events-none absolute top-4 z-10 max-w-md rounded-lg bg-black/80 px-4 py-2 text-center text-sm">
            {said}
          </p>
        )}
        {error && (
          <div data-player-overlay className="absolute z-10 flex max-w-md flex-col items-center gap-3 rounded-lg bg-black/80 p-4 text-center text-sm">
            <p>{busy ? 'The server is converting as many streams as it can. Try again when someone stops watching.' : error}</p>
            <Button size="sm" variant="secondary" onClick={() => restartWith({})}>
              Try again
            </Button>
          </div>
        )}
        {skipped && !loading && !error && (
          <div data-player-overlay role="status" className="absolute bottom-28 left-4 z-10 flex items-center gap-3 rounded-lg bg-black/80 p-3 text-sm">
            <p>{skippedWords(skipped.kinds)}</p>
            <Button size="sm" variant="secondary" onClick={() => goBack(skipped)}>
              Go back
            </Button>
          </div>
        )}
        {offer && !error && !upNext && (
          <Button data-player-overlay className="absolute right-4 bottom-28 z-10" onClick={() => skip(offer, false)}>
            Skip {offer.kind}
          </Button>
        )}
        {next && upNext && !error && (
          <div data-player-overlay className="absolute right-4 bottom-28 z-10 flex max-w-xs items-center gap-3 rounded-lg bg-black/80 p-3 text-sm">
            <div className="min-w-0">
              <p className="text-white/70">Up next</p>
              <p className="truncate font-medium">
                S{String(next.seasonNumber ?? 0).padStart(2, '0')}E{String(next.episodeNumber ?? 0).padStart(2, '0')}
                {next.name ? ` · ${next.name}` : ''}
              </p>
            </div>
            <Button size="sm" onClick={() => void playNext()}>
              Play now
            </Button>
          </div>
        )}
        <PlayerBar
          ref={bar}
          videoRef={video}
          duration={session?.duration ?? 0}
          chapters={session?.chapters ?? []}
          marks={session?.marks ?? []}
          previews={session?.previews ?? null}
          shown={controlsShown}
          fullscreen={fullscreen}
          onFullscreen={toggleFullscreen}
          onActivity={revealControls}
          portalContainer={portalContainer}
        />
        {info && session && (
          <div data-player-overlay className="absolute top-3 right-3 z-10 max-w-sm space-y-1 rounded-lg bg-black/80 p-4 text-sm">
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
