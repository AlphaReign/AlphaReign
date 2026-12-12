// What this browser can play, asked of the browser itself (not a list of browsers): the
// capability profile the server decides with (docs/streaming/playback.md).

import type { PlayProfile } from './api'

const VIDEO: { codec: string; mime: string; hdr?: boolean; depth10?: boolean }[] = [
  { codec: 'h264', mime: 'video/mp4; codecs="avc1.640033"' },
  { codec: 'hevc', mime: 'video/mp4; codecs="hvc1.1.6.L153.B0"' },
  { codec: 'hevc', mime: 'video/mp4; codecs="hvc1.2.4.L153.B0"', depth10: true, hdr: true },
  { codec: 'av1', mime: 'video/mp4; codecs="av01.0.12M.08"' },
  { codec: 'av1', mime: 'video/mp4; codecs="av01.0.12M.10"', depth10: true, hdr: true },
  { codec: 'vp9', mime: 'video/mp4; codecs="vp09.00.40.08"' },
]

const AUDIO: { codec: string; mime: string; channels: number }[] = [
  { codec: 'aac', mime: 'audio/mp4; codecs="mp4a.40.2"', channels: 2 },
  { codec: 'mp3', mime: 'audio/mp4; codecs="mp4a.40.34"', channels: 2 },
  { codec: 'opus', mime: 'audio/mp4; codecs="opus"', channels: 2 },
  { codec: 'flac', mime: 'audio/mp4; codecs="flac"', channels: 2 },
  { codec: 'ac3', mime: 'audio/mp4; codecs="ac-3"', channels: 6 },
  { codec: 'eac3', mime: 'audio/mp4; codecs="ec-3"', channels: 8 },
]

/** Media Source Extensions where they exist (Chrome, Edge, Firefox); Safari's own player otherwise. */
function supports(mime: string): boolean {
  const ms = (globalThis as { ManagedMediaSource?: typeof MediaSource }).ManagedMediaSource ?? globalThis.MediaSource
  if (ms?.isTypeSupported(mime)) return true
  return document.createElement('video').canPlayType(mime) === 'probably'
}

/** Whether the screen and decoder show HDR (PQ) for this codec. */
async function showsHdr(mime: string): Promise<boolean> {
  if (!window.matchMedia?.('(dynamic-range: high)').matches) return false
  try {
    const info = await navigator.mediaCapabilities.decodingInfo({
      type: 'media-source',
      video: { contentType: mime, width: 3840, height: 2160, bitrate: 20_000_000, framerate: 24, transferFunction: 'pq', colorGamut: 'rec2020' },
    } as MediaDecodingConfiguration)
    return info.supported
  } catch {
    return false
  }
}

let cached: Promise<PlayProfile> | null = null

/** The profile, worked out once per page. */
export function playbackProfile(): Promise<PlayProfile> {
  cached ??= build()
  return cached
}

async function build(): Promise<PlayProfile> {
  const video = new Map<string, { codec: string; bitDepth: number[]; hdr: string[] }>()
  for (const v of VIDEO) {
    if (!supports(v.mime)) continue
    const entry = video.get(v.codec) ?? { codec: v.codec, bitDepth: [8], hdr: [] }
    if (v.depth10 && !entry.bitDepth.includes(10)) entry.bitDepth.push(10)
    if (v.hdr && (await showsHdr(v.mime))) entry.hdr = ['hdr10', 'hlg']
    video.set(v.codec, entry)
  }
  const audio = AUDIO.filter((a) => supports(a.mime)).map((a) => ({ codec: a.codec, maxChannels: a.channels }))
  const containers = ['mp4']
  if (supports('video/webm; codecs="vp9,opus"')) containers.push('webm')
  return {
    containers,
    video: [...video.values()],
    audio,
    // The page draws all three itself (ASS and PGS with renderers loaded when needed), so no
    // subtitle makes the server burn it into the picture.
    subtitles: { text: ['webvtt'], styled: ['ass'], image: ['pgs'] },
    maxBitrate: 0,
    // The screen in device pixels: a converted picture is not made larger than this shows.
    displayHeight: Math.round(window.screen.height * (window.devicePixelRatio || 1)),
  }
}
