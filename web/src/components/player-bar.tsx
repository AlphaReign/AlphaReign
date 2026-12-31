// The player's own bar: where playing is, with a small picture while seeking, chapters and the parts that can
// be skipped, and what a browser's bar has besides: sound, speed, picture in picture, another screen, full screen.

import { CastIcon, GaugeIcon, MaximizeIcon, MinimizeIcon, PauseIcon, PictureInPicture2Icon, PlayIcon, RotateCcwIcon, RotateCwIcon, Volume2Icon, VolumeXIcon } from 'lucide-react'
import { type KeyboardEvent, type PointerEvent, type RefObject, useCallback, useEffect, useImperativeHandle, useRef, useState } from 'react'

import { Button } from '@/components/ui/button'
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuGroup,
  DropdownMenuLabel,
  DropdownMenuRadioGroup,
  DropdownMenuRadioItem,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu'
import { type Chapter, chapterStarts, clock, fit, partAt, pictureAt, type Previews, spoken } from '@/lib/player-bar'
import { serverUrl } from '@/lib/server'
import type { Mark } from '@/lib/skipping'

const SPEEDS = [0.5, 0.75, 1, 1.25, 1.5, 1.75, 2]
/** Seconds of one step with the keys and the two buttons. */
const STEP = 10
/** Several quick steps become one jump: each may cost the server a new start. */
const SETTLE = 400

/** What the viewer set stays while one episode follows another. */
const kept = { speed: 1, volume: 1, muted: false }

/** Safari's own ways to another screen and to picture in picture. */
interface SafariVideo extends HTMLVideoElement {
  webkitShowPlaybackTargetPicker?: () => void
  webkitSupportsPresentationMode?: (mode: string) => boolean
  webkitSetPresentationMode?: (mode: string) => void
  webkitPresentationMode?: string
}

export interface PlayerBarHandle {
  /** Move by so many seconds, as the arrow keys do. */
  step: (seconds: number) => void
  /** Louder or quieter, from -1 to 1. */
  louder: (by: number) => void
}

export function PlayerBar({
  ref,
  videoRef,
  duration,
  chapters,
  marks,
  previews,
  shown,
  fullscreen,
  onFullscreen,
  onActivity,
  portalContainer,
}: {
  ref: RefObject<PlayerBarHandle | null>
  videoRef: RefObject<HTMLVideoElement | null>
  /** What the server says; the browser may know less while a stream is being made. */
  duration: number
  chapters: Chapter[]
  marks: Mark[]
  previews: Previews | null
  shown: boolean
  fullscreen: boolean
  onFullscreen: () => void
  onActivity: () => void
  portalContainer: HTMLElement | undefined
}) {
  const [at, setAt] = useState(0)
  const [told, setTold] = useState(0)
  const [paused, setPaused] = useState(true)
  const [buffered, setBuffered] = useState(0)
  const [sound, setSound] = useState({ volume: 1, muted: false, fixed: false })
  const [speed, setSpeed] = useState(kept.speed)
  const [smallWindow, setSmallWindow] = useState(false)
  const [otherScreen, setOtherScreen] = useState(false)
  /** Where the pointer is on the bar. */
  const [hover, setHover] = useState<number | null>(null)
  /** Where it would go: while dragging, or while steps with the keys are still coming. */
  const [target, setTarget] = useState<number | null>(null)
  const [dragging, setDragging] = useState(false)
  const track = useRef<HTMLDivElement>(null)
  const settle = useRef<{ timer: number; to: number } | null>(null)
  const loadedSheets = useRef(new Set<string>())

  const [canShrink, setCanShrink] = useState(false)

  useEffect(() => {
    const element = videoRef.current as SafariVideo | null
    if (!element) return
    element.volume = kept.volume
    element.muted = kept.muted
    // The browser goes back to the default speed whenever another stream is loaded.
    element.defaultPlaybackRate = kept.speed
    element.playbackRate = kept.speed
    const time = () => {
      setAt(element.currentTime)
      setTold(Number.isFinite(element.duration) ? element.duration : 0)
      const { buffered: parts, currentTime } = element
      let end = 0
      for (let i = 0; i < parts.length; i++) {
        if (parts.start(i) <= currentTime + 0.5 && parts.end(i) >= currentTime) {
          end = parts.end(i)
          break
        }
      }
      setBuffered(end)
    }
    const playing = () => {
      setPaused(element.paused)
      setCanShrink(document.pictureInPictureEnabled || element.webkitSupportsPresentationMode?.('picture-in-picture') === true)
    }
    const volume = () => {
      kept.volume = element.volume
      kept.muted = element.muted
      setSound((s) => ({ ...s, volume: element.volume, muted: element.muted }))
    }
    const rate = () => {
      if (element.playbackRate > 0) setSpeed(element.playbackRate)
    }
    const windowed = () => setSmallWindow(document.pictureInPictureElement === element || element.webkitPresentationMode === 'picture-in-picture')
    const screens = (e: Event) => setOtherScreen((e as Event & { availability?: string }).availability === 'available')
    const heard: [string, (e: Event) => void][] = [
      ...['timeupdate', 'progress', 'seeking', 'seeked', 'loadedmetadata'].map((name): [string, () => void] => [name, time]),
      ...['play', 'pause', 'playing', 'ended', 'emptied'].map((name): [string, () => void] => [name, playing]),
      ['volumechange', volume],
      ['ratechange', rate],
      ['enterpictureinpicture', windowed],
      ['leavepictureinpicture', windowed],
      ['webkitpresentationmodechanged', windowed],
    ]
    for (const [name, does] of heard) element.addEventListener(name, does)
    if (element.webkitShowPlaybackTargetPicker) element.addEventListener('webkitplaybacktargetavailabilitychanged', screens)
    else void element.remote?.watchAvailability((available) => setOtherScreen(available)).catch(() => {})
    playing()
    time()
    // On an iPhone and iPad only the buttons of the device change how loud it is.
    const touch = matchMedia('(pointer: coarse)').matches && element.webkitShowPlaybackTargetPicker !== undefined
    setSound({ volume: element.volume, muted: element.muted, fixed: touch })
    return () => {
      for (const [name, does] of heard) element.removeEventListener(name, does)
      element.removeEventListener('webkitplaybacktargetavailabilitychanged', screens)
      if (!element.webkitShowPlaybackTargetPicker) void element.remote?.cancelWatchAvailability().catch(() => {})
      if (settle.current) window.clearTimeout(settle.current.timer)
    }
  }, [videoRef])

  const length = duration > 0 ? duration : told
  const go = useCallback(
    (to: number) => {
      if (videoRef.current) videoRef.current.currentTime = to
      setAt(to)
      setTarget(null)
    },
    [videoRef],
  )
  /** Show the picture of this moment now, and go there when no further step follows. */
  const aim = useCallback(
    (to: number) => {
      onActivity()
      if (settle.current) window.clearTimeout(settle.current.timer)
      setTarget(to)
      const timer = window.setTimeout(() => {
        settle.current = null
        go(to)
      }, SETTLE)
      settle.current = { timer, to }
    },
    [go, onActivity],
  )
  const step = useCallback(
    (seconds: number) => {
      if (length <= 0) return
      const from = settle.current?.to ?? videoRef.current?.currentTime ?? 0
      // Not to the very end: that would be the next episode.
      aim(Math.min(Math.max(0, from + seconds), Math.max(from, length - 2)))
    },
    [aim, length, videoRef],
  )
  const louder = useCallback(
    (by: number) => {
      const element = videoRef.current
      if (!element) return
      onActivity()
      element.volume = Math.min(1, Math.max(0, Math.round((element.volume + by) * 20) / 20))
      element.muted = element.volume === 0
    },
    [videoRef, onActivity],
  )
  useImperativeHandle(ref, () => ({ step, louder }), [step, louder])

  const placeOf = (event: PointerEvent) => {
    const box = track.current?.getBoundingClientRect()
    if (!box || box.width === 0) return 0
    return Math.min(1, Math.max(0, (event.clientX - box.left) / box.width)) * length
  }
  const pointer = {
    onPointerDown: (event: PointerEvent<HTMLDivElement>) => {
      if (event.button !== 0 || length <= 0) return
      event.currentTarget.setPointerCapture(event.pointerId)
      if (settle.current) window.clearTimeout(settle.current.timer)
      settle.current = null
      setDragging(true)
      setTarget(placeOf(event))
      onActivity()
    },
    onPointerMove: (event: PointerEvent<HTMLDivElement>) => {
      if (length <= 0) return
      if (dragging) {
        setTarget(placeOf(event))
        onActivity()
      } else if (event.pointerType === 'mouse') setHover(placeOf(event))
    },
    onPointerUp: (event: PointerEvent<HTMLDivElement>) => {
      if (!dragging) return
      setDragging(false)
      go(placeOf(event))
    },
    onPointerCancel: () => {
      setDragging(false)
      setTarget(null)
    },
    onPointerLeave: () => setHover(null),
  }
  const onKeyDown = (event: KeyboardEvent) => {
    const steps: Record<string, number> = { ArrowLeft: -STEP, ArrowDown: -STEP, ArrowRight: STEP, ArrowUp: STEP, PageUp: 60, PageDown: -60, Home: -length, End: length }
    const by = steps[event.key]
    if (by === undefined || event.metaKey || event.ctrlKey || event.altKey) return
    event.preventDefault()
    step(by)
  }

  const toggle = () => {
    const element = videoRef.current
    if (!element) return
    if (element.paused) void element.play().catch(() => {})
    else element.pause()
  }
  const shrink = () => {
    const element = videoRef.current as SafariVideo | null
    if (!element) return
    if (document.pictureInPictureElement === element) void document.exitPictureInPicture().catch(() => {})
    else if (document.pictureInPictureEnabled) void element.requestPictureInPicture().catch(() => {})
    else element.webkitSetPresentationMode?.(element.webkitPresentationMode === 'picture-in-picture' ? 'inline' : 'picture-in-picture')
  }
  const toOtherScreen = () => {
    const element = videoRef.current as SafariVideo | null
    if (element?.webkitShowPlaybackTargetPicker) element.webkitShowPlaybackTargetPicker()
    else void element?.remote?.prompt().catch(() => {})
  }

  const now = target ?? at
  const percent = (seconds: number) => `${length > 0 ? Math.min(100, Math.max(0, (seconds / length) * 100)) : 0}%`
  const look = target ?? hover
  const long = length >= 3600
  const part = partAt(now, chapters, marks)
  const silent = sound.muted || sound.volume === 0
  const round = 'size-8 text-white sm:size-9 hover:bg-white/15 hover:text-white aria-expanded:bg-white/15 aria-expanded:text-white'

  return (
    <div
      role="group"
      aria-label="Player"
      onFocus={onActivity}
      className={`absolute inset-x-0 bottom-0 z-10 bg-gradient-to-t from-black/85 via-black/50 to-transparent px-3 pt-10 pb-[max(0.5rem,env(safe-area-inset-bottom))] transition-opacity duration-300 sm:px-4 ${shown ? 'opacity-100' : 'pointer-events-none opacity-0'}`}
    >
      <div ref={track} data-hold={dragging || undefined} className="group/track relative flex h-6 cursor-pointer touch-none items-center" {...pointer}>
        {look !== null && length > 0 && (
          <Look at={look} left={percent(look)} long={long} part={partAt(look, chapters, marks)} previews={previews} loadedSheets={loadedSheets} />
        )}
        <input
          type="range"
          data-player="seek"
          className="peer pointer-events-none absolute inset-0 m-0 size-full opacity-0"
          aria-label="Position"
          aria-valuetext={`${spoken(now)} of ${spoken(length)}${part ? `, ${part}` : ''}`}
          min={0}
          max={Math.floor(length)}
          step={1}
          value={Math.floor(now)}
          disabled={length <= 0}
          onKeyDown={onKeyDown}
          onChange={(e) => aim(Number(e.target.value))}
        />
        <div className="relative h-1 w-full rounded-full bg-white/25 outline-offset-4 outline-white transition-[height] group-hover/track:h-1.5 peer-focus-visible:h-1.5 peer-focus-visible:outline-2">
          <div className="absolute inset-y-0 left-0 rounded-full bg-white/30" style={{ width: percent(buffered) }} />
          {hover !== null && !dragging && <div className="absolute inset-y-0 left-0 rounded-full bg-white/25" style={{ width: percent(hover) }} />}
          <div className="absolute inset-y-0 left-0 rounded-full bg-white" style={{ width: percent(now) }} />
          {chapterStarts(chapters, length).map((start) => (
            <div key={start} data-chapter className="absolute inset-y-0 w-0.5 -translate-x-1/2 bg-black" style={{ left: percent(start) }} />
          ))}
          {marks.map((m) => (
            <div
              key={`${m.kind}:${m.start}`}
              data-mark={m.kind}
              className="absolute -bottom-1.5 h-0.75 min-w-1 rounded-full bg-amber-400"
              style={{ left: percent(m.start), width: percent(Math.min(m.end, length) - m.start) }}
            />
          ))}
          <div
            className={`absolute top-1/2 size-3.5 -translate-1/2 rounded-full bg-white shadow transition-transform ${dragging ? 'scale-125' : 'group-hover/track:scale-110'}`}
            style={{ left: percent(now) }}
          />
        </div>
      </div>
      <div className="flex items-center sm:gap-1">
        <Button variant="ghost" size="icon" className={round} aria-label={paused ? 'Play' : 'Pause'} onClick={toggle}>
          {paused ? <PlayIcon className="size-5 fill-current" /> : <PauseIcon className="size-5 fill-current" />}
        </Button>
        <Button variant="ghost" size="icon" className={round} aria-label={`Back ${STEP} seconds`} onClick={() => step(-STEP)}>
          <RotateCcwIcon />
        </Button>
        <Button variant="ghost" size="icon" className={round} aria-label={`Forward ${STEP} seconds`} onClick={() => step(STEP)}>
          <RotateCwIcon />
        </Button>
        <Button
          variant="ghost"
          size="icon"
          className={round}
          aria-label={silent ? 'Sound on' : 'Mute'}
          onClick={() => {
            const element = videoRef.current
            if (!element) return
            if (silent && element.volume === 0) element.volume = 0.5
            element.muted = !silent
          }}
        >
          {silent ? <VolumeXIcon /> : <Volume2Icon />}
        </Button>
        {!sound.fixed && (
          <input
            type="range"
            data-player="volume"
            className="h-6 w-20 cursor-pointer accent-white max-sm:hidden"
            aria-label="Volume"
            aria-valuetext={silent ? 'muted' : `${Math.round(sound.volume * 100)} percent`}
            min={0}
            max={1}
            step={0.05}
            value={silent ? 0 : sound.volume}
            onChange={(e) => {
              const element = videoRef.current
              if (!element) return
              element.volume = Number(e.target.value)
              element.muted = element.volume === 0
            }}
          />
        )}
        <p className="px-1.5 text-sm whitespace-nowrap text-white/90 tabular-nums" aria-hidden>
          {clock(now, long)} <span className="text-white/60">/ {clock(length)}</span>
        </p>
        <p className="min-w-0 flex-1 truncate text-sm text-white/60 max-sm:invisible" aria-hidden>
          {part}
        </p>
        <DropdownMenu>
          <DropdownMenuTrigger render={<Button variant="ghost" size={speed === 1 ? 'icon' : 'default'} className={`${round} ${speed === 1 ? '' : 'w-auto'}`} aria-label={`Speed, ${speed}`} />}>
            {speed === 1 ? <GaugeIcon /> : `${speed}×`}
          </DropdownMenuTrigger>
          <DropdownMenuContent align="end" side="top" container={portalContainer}>
            <DropdownMenuGroup>
              <DropdownMenuLabel>Speed</DropdownMenuLabel>
              <DropdownMenuRadioGroup
                value={String(speed)}
                onValueChange={(value: string) => {
                  kept.speed = Number(value)
                  if (!videoRef.current) return
                  videoRef.current.defaultPlaybackRate = kept.speed
                  videoRef.current.playbackRate = kept.speed
                }}
              >
                {SPEEDS.map((s) => (
                  <DropdownMenuRadioItem key={s} value={String(s)}>
                    {s === 1 ? 'Normal' : `${s}×`}
                  </DropdownMenuRadioItem>
                ))}
              </DropdownMenuRadioGroup>
            </DropdownMenuGroup>
          </DropdownMenuContent>
        </DropdownMenu>
        {otherScreen && (
          <Button variant="ghost" size="icon" className={round} aria-label="Play on another screen" onClick={toOtherScreen}>
            <CastIcon />
          </Button>
        )}
        {canShrink && (
          <Button variant="ghost" size="icon" className={round} aria-label="Picture in picture" aria-pressed={smallWindow} onClick={shrink}>
            <PictureInPicture2Icon />
          </Button>
        )}
        <Button variant="ghost" size="icon" className={round} aria-label={fullscreen ? 'Exit full screen' : 'Full screen'} onClick={onFullscreen}>
          {fullscreen ? <MinimizeIcon /> : <MaximizeIcon />}
        </Button>
      </div>
    </div>
  )
}

/** The moment under the pointer or the one aimed at: its picture, when there is one, its time and its part. */
function Look({
  at,
  left,
  long,
  part,
  previews,
  loadedSheets,
}: {
  at: number
  left: string
  long: boolean
  part: string
  previews: Previews | null
  loadedSheets: RefObject<Set<string>>
}) {
  const place = previews && previews.count > 0 ? pictureAt(previews, at) : null
  const url = previews && place ? serverUrl(previews.url.replace('{n}', String(place.sheet))) : null
  const [loaded, setLoaded] = useState<string | null>(() => (url && loadedSheets.current.has(url) ? url : null))
  const ready = url !== null && (loaded === url || loadedSheets.current.has(url))
  useEffect(() => {
    if (!url || loadedSheets.current.has(url)) return
    let image: HTMLImageElement | null = null
    const timer = window.setTimeout(() => {
      image = new Image()
      image.onload = () => {
        loadedSheets.current.add(url)
        setLoaded(url)
      }
      image.src = url
    }, 40)
    return () => {
      window.clearTimeout(timer)
      if (image) {
        image.onload = null
        image.src = ''
      }
    }
  }, [url, loadedSheets])
  const scale = previews ? fit(previews, 208, 208) : 1
  const width = previews ? Math.round(previews.width * scale) : 0
  // Half of it: at both ends it stays on the bar.
  const half = Math.max(width / 2 + 2, 40)
  return (
    <div
      aria-hidden
      data-look
      className="pointer-events-none absolute bottom-full mb-1 flex -translate-x-1/2 flex-col items-center gap-1 text-white"
      style={{ left: `clamp(${half}px, ${left}, calc(100% - ${half}px))` }}
    >
      {previews && place && url && (
        <div
          data-picture={ready ? 'shown' : 'waiting'}
          className="overflow-hidden rounded-md bg-neutral-900 shadow-lg ring-2 ring-white/80"
          style={{
            width,
            height: Math.round(previews.height * scale),
            backgroundImage: ready ? `url("${url}")` : undefined,
            backgroundSize: `${previews.width * previews.columns * scale}px ${previews.height * previews.rows * scale}px`,
            backgroundPosition: `-${place.x * scale}px -${place.y * scale}px`,
          }}
        />
      )}
      <p className="rounded bg-black/80 px-1.5 py-0.5 text-xs whitespace-nowrap tabular-nums">
        {clock(at, long)}
        {part && <span className="text-white/70"> · {part}</span>}
      </p>
    </div>
  )
}
