# Streaming

Status 2026-12-11: phase 1 is built on branch `streaming`, and remux playback in a browser is proven
with exact seeking. Transcoding comes next (phase 3).

| File | What |
|---|---|
| `decisions.md` | The owner's answers to the design questions |
| `api.md` | Contract draft 1: the session and segment API all clients follow |
| `playback.md` | Direct play, remux or transcode; what a client says it can play |
| `engine.md` | The engine interface a Rust engine can replace; sharing one machine; cache |
| `web-player.md` | The player in the server's web app, and how the web part is cut out on its own |
| `smoother.md` | Where Jellyfin, Emby and Plex lose time; the numbers that decide "smoother" |
| `measurements.md` | ffmpeg on the development Mac, and AlphaReign against Jellyfin |
| `clients.md` | Client families, repositories and the brief for each client |
| `risks.md` | Risks |

The harness that measures it all is in `tools/bench` (its own Rust project, not part of releases).

## 0.2.0 contains

- Watching in the server's web app: direct play, remux to HLS (fMP4), transcode with ffmpeg.
- The decision per stream (video, audio, subtitle), shown to the viewer with its reasons.
- Hardware transcoding where it tests good (VideoToolbox, Quick Sync, VAAPI, NVENC), else software.
- HDR to SDR where the machine can do it; HDR as it is to screens that show HDR.
- Audio tracks as separate renditions; text subtitles as WebVTT; ASS and PGS drawn by the player.
- Exact seeking, a segment cache, throttling, several streams at once within a measured budget.
- Resume positions; watched at 90 percent, counted for delete-after-watching.
- A watch-first home, Play buttons on title and episode pages.
- Per-library access for users (default: all).
- Now playing for admins, stream settings, per-user limit outside the home.
- The Docker image with jellyfin-ffmpeg; the example Docker file passes the graphics device.
- The contract (`api.md`) frozen as version 1.

## 0.2.0 leaves out

Native clients (1.0.0 and later), the Cast receiver and TV web apps, a relay service, music, live
TV, offline downloads, watching together, skip intro, the Rust engine (right after 0.2.0), adaptive
bitrate ladders. Seek-bar pictures come in 0.2.x.

## Phases

1. **File facts. Done.** Every stream of every file and its keyframe index, read in the background
   (`read_media_facts` job, every 10 minutes and on demand); the index comes from the file's own
   Matroska Cues or MP4 sample tables in milliseconds, or from its packets when it has none. The
   original file with byte ranges and no compression. Resume positions. The Streaming settings. ffmpeg
   found beside the program or on the system, tested at start (encoders with a real one-second encode,
   filters), shown on the Health page.
2. **Engine and remux. Proven, not finished.** Sessions, media tokens, playlists from the index,
   segments cut by us from ffmpeg's fragmented MP4, waiting without polling, throttling by not reading
   ffmpeg, exact seeks. Measured in a browser against Jellyfin (`measurements.md`). Still to do: the
   shared cache across sessions with its size cap, the start-of-file gap notice, an engine trait around
   it (the code is already split that way), session sharing between tabs.
3. **Transcode.** Software, VideoToolbox, Quick Sync, VAAPI, NVENC; tone mapping; WebVTT; burn-in
   fallback; per-job fallback to software.
4. **Web player and home.** Player page, Play buttons, watch-first home, subtitles drawn in the page,
   info panel, Up next, per-library access.
5. **Several streams and measuring.** Budget, admission, priority, Now playing; harness runs on the
   reference NAS (with permission).
6. **0.2.0.** Contract version 1 frozen, design tokens published, native sign-in.
7. **First client:** `apple` (iPhone, iPad, Mac, Apple TV); its release is 1.0.0. Then the others in
   the order in `clients.md`.
