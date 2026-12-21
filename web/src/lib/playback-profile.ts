// What this browser can play, asked of the browser itself (not a list of browsers): the
// capability profile the server decides with (docs/streaming/playback.md).

import type { PlayProfile } from './api'

interface VideoProbe {
  codec: string
  mime: string
  hdr?: boolean
  depth10?: boolean
  maxWidth: number
  maxHeight: number
}

const VIDEO: VideoProbe[] = [
  { codec: 'h264', mime: 'video/mp4; codecs="avc1.640028"', maxWidth: 1920, maxHeight: 1080 },
  { codec: 'h264', mime: 'video/mp4; codecs="avc1.640033"', maxWidth: 3840, maxHeight: 2160 },
  { codec: 'hevc', mime: 'video/mp4; codecs="hvc1.1.6.L123.B0"', maxWidth: 1920, maxHeight: 1080 },
  { codec: 'hevc', mime: 'video/mp4; codecs="hvc1.1.6.L153.B0"', maxWidth: 3840, maxHeight: 2160 },
  { codec: 'hevc', mime: 'video/mp4; codecs="hvc1.2.4.L123.B0"', depth10: true, hdr: true, maxWidth: 1920, maxHeight: 1080 },
  { codec: 'hevc', mime: 'video/mp4; codecs="hvc1.2.4.L153.B0"', depth10: true, hdr: true, maxWidth: 3840, maxHeight: 2160 },
  { codec: 'av1', mime: 'video/mp4; codecs="av01.0.08M.08"', maxWidth: 1920, maxHeight: 1080 },
  { codec: 'av1', mime: 'video/mp4; codecs="av01.0.12M.08"', maxWidth: 3840, maxHeight: 2160 },
  { codec: 'av1', mime: 'video/mp4; codecs="av01.0.12M.10"', depth10: true, hdr: true, maxWidth: 3840, maxHeight: 2160 },
  { codec: 'vp9', mime: 'video/mp4; codecs="vp09.00.40.08"', maxWidth: 3840, maxHeight: 2160 },
]

const AUDIO: { codec: string; mime: string; channels: number[] }[] = [
  { codec: 'aac', mime: 'audio/mp4; codecs="mp4a.40.2"', channels: [8, 6, 2] },
  { codec: 'mp3', mime: 'audio/mp4; codecs="mp4a.40.34"', channels: [2] },
  { codec: 'opus', mime: 'audio/mp4; codecs="opus"', channels: [8, 6, 2] },
  { codec: 'flac', mime: 'audio/mp4; codecs="flac"', channels: [8, 6, 2] },
  { codec: 'ac3', mime: 'audio/mp4; codecs="ac-3"', channels: [6, 2] },
  { codec: 'eac3', mime: 'audio/mp4; codecs="ec-3"', channels: [8, 6, 2] },
]

function mediaSourceCtor(): typeof MediaSource | undefined {
  return (globalThis as { ManagedMediaSource?: typeof MediaSource }).ManagedMediaSource ?? globalThis.MediaSource
}

/** Media Source Extensions where they exist (Chrome, Edge, Firefox, modern Safari); native <video> only when MSE is absent (iPhone Safari). */
function supportsStream(mime: string): boolean {
  const ms = mediaSourceCtor()
  if (ms) return ms.isTypeSupported(mime)
  return document.createElement('video').canPlayType(mime) === 'probably'
}

async function maxAudioChannels(mime: string, candidates: number[]): Promise<number> {
  const type = mediaSourceCtor() ? 'media-source' : 'file'
  if (navigator.mediaCapabilities?.decodingInfo) {
    for (const ch of candidates) {
      if (ch <= 2) return ch
      try {
        const info = await navigator.mediaCapabilities.decodingInfo({
          type,
          audio: { contentType: mime, channels: String(ch), bitrate: ch * 64_000, samplerate: 48_000 },
        } as MediaDecodingConfiguration)
        if (info.supported) return ch
      } catch {
        // Fall through to fewer channels.
      }
    }
  }
  return candidates[candidates.length - 1] ?? 2
}

/** Whether the screen and decoder show HDR (PQ) for this codec. */
async function showsHdr(mime: string): Promise<boolean> {
  if (!window.matchMedia?.('(dynamic-range: high)').matches) return false
  const type = mediaSourceCtor() ? 'media-source' : 'file'
  try {
    const info = await navigator.mediaCapabilities.decodingInfo({
      type,
      video: { contentType: mime, width: 3840, height: 2160, bitrate: 20_000_000, framerate: 24, transferFunction: 'pq', colorGamut: 'rec2020' },
    } as MediaDecodingConfiguration)
    return info.supported
  } catch {
    return false
  }
}

function currentDisplayHeight(): number {
  const dpr = window.devicePixelRatio || 1
  // On a portrait phone or tablet, fullscreen video rotates to landscape where the shorter screen side is the vertical height.
  const screenShort = Math.min(window.screen.width || 0, window.screen.height || 0)
  const cssHeight = Math.max(screenShort, window.innerHeight || 0) || window.screen.height || 1080
  return Math.round(cssHeight * dpr)
}

let cachedBase: Promise<Omit<PlayProfile, 'displayHeight'>> | null = null

/** The profile: codec capabilities probed once, display height refreshed for the current monitor/orientation. */
export async function playbackProfile(): Promise<PlayProfile> {
  cachedBase ??= buildBase()
  const base = await cachedBase
  return { ...base, displayHeight: currentDisplayHeight() }
}

async function buildBase(): Promise<Omit<PlayProfile, 'displayHeight'>> {
  const video = new Map<string, { codec: string; bitDepth: number[]; hdr: string[]; maxWidth: number; maxHeight: number }>()
  for (const v of VIDEO) {
    if (!supportsStream(v.mime)) continue
    const entry = video.get(v.codec) ?? { codec: v.codec, bitDepth: [8], hdr: [], maxWidth: v.maxWidth, maxHeight: v.maxHeight }
    entry.maxWidth = Math.max(entry.maxWidth, v.maxWidth)
    entry.maxHeight = Math.max(entry.maxHeight, v.maxHeight)
    if (v.depth10 && !entry.bitDepth.includes(10)) entry.bitDepth.push(10)
    if (v.hdr && entry.hdr.length === 0 && (await showsHdr(v.mime))) entry.hdr = ['hdr10', 'hlg']
    video.set(v.codec, entry)
  }
  const audio: { codec: string; maxChannels: number }[] = []
  for (const a of AUDIO) {
    if (!supportsStream(a.mime)) continue
    audio.push({ codec: a.codec, maxChannels: await maxAudioChannels(a.mime, a.channels) })
  }
  const containers = ['mp4']
  if (supportsStream('video/webm; codecs="vp09.00.40.08,opus"') || supportsStream('video/webm; codecs="vp9,opus"')) {
    containers.push('webm')
  }
  return {
    containers,
    video: [...video.values()],
    audio,
    // The page draws all three itself (ASS and PGS with renderers loaded when needed), so no
    // subtitle makes the server burn it into the picture.
    subtitles: { text: ['webvtt'], styled: ['ass'], image: ['pgs'] },
    maxBitrate: 0,
  }
}
