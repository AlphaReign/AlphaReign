# Streaming: first design

Status: draft, 2026-12-11. Nothing here is built yet. Points marked **[Qn]** wait on an answer in
`questions.md`.

| File | What |
|---|---|
| `questions.md` | Questions for the owner, with recommendations |
| `playback.md` | Direct play, remux or transcode; what a client says it can play |
| `api.md` | Session and segment API: first draft of the contract all clients follow |
| `engine.md` | The transcoder interface a Rust engine can replace; sharing one machine; cache |
| `web-player.md` | The player inside the server's web app |
| `smoother.md` | Where Jellyfin, Emby and Plex lose time, and the numbers that decide "smoother" |
| `measurements.md` | ffmpeg on the development Mac: start-up, speed, threads, several streams |
| `clients.md` | Client families, repositories, the one-app question |
| `risks.md` | Risks |

## 0.2.0 contains

- Watching from the server in a browser: direct play, remux to HLS (fMP4), transcode with ffmpeg.
- The decision per stream (video, audio, subtitle), shown to the viewer with its reasons.
- Hardware transcoding where it tests good: VideoToolbox, Quick Sync, VAAPI, NVENC; software otherwise.
- HDR to SDR tone mapping where the machine can do it; HDR passthrough to clients that show HDR.
- Audio tracks as separate renditions; text subtitles as WebVTT; ASS and PGS drawn in the player **[Q5]**.
- Exact seeking, a segment cache, throttling, several streams at once with a measured budget.
- Resume position per user, watched near the end **[Q6]**.
- A watch-first home and Play buttons on title and episode pages **[Q4]**.
- Per-library access for users **[Q2]**.
- Now playing for admins (who, what, how, server load), stream settings.
- The contract (`api.md`) at draft 1, used by the web player.

## 0.2.0 leaves out

- Native clients (from 1.0.0), the Cast receiver, TV web apps.
- Remote access through an AlphaReign relay; remote play through the owner's own proxy is in **[Q1]**.
- Music streaming **[Q10]**, live TV, offline downloads, watching together, skip intro **[Q15]**.
- The Rust engine (after 0.2.0, remux first **[Q12]**).
- Adaptive bitrate ladders (one quality per session, changed by the viewer or the server).

## Phases

1. **File facts.** Full stream facts for every file (all tracks, HDR, bit depth) and a keyframe index,
   read in the background after scan and import. Range-request file serving with no compression.
   Resume positions. Streaming settings group. ffmpeg choice and capability test **[Q3]**.
2. **Engine and remux.** `ar-stream` crate, the `Engine` interface, `FfmpegEngine`, sessions, media
   tokens, playlists from the index, segment waiting without polling, cache, throttling, seeking.
   First playback in a browser by remux.
3. **Transcode.** Software, VideoToolbox, then Quick Sync and VAAPI, NVENC; tone mapping; audio
   renditions; WebVTT; burn-in fallback; hardware fallback per job.
4. **Web player.** Player page, Play buttons, watch-first home, subtitles drawn in the page, info
   panel, Up next.
5. **Several streams and measuring.** Budget, admission, priority, Now playing; the measuring harness;
   the same runs against Jellyfin; tuning. Then the reference NAS (with permission).
6. **0.2.0 release.** Contract frozen as version 1, design tokens published.
7. **First client.** `apple` (iPhone, Mac, Apple TV) by its own agent, release 1.0.0. Then the other
   families in the order in `clients.md`.

## Not decided here

How the server signs in native apps, and how remote access works, wait on **[Q1]**.
