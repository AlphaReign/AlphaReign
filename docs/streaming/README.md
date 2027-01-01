# Streaming

Status 2026-12-11 (third run): phases 1 and 2 are built; phase 3 (transcoding) is built for software
and VideoToolbox and measured, with Quick Sync, VAAPI and NVENC written and unit-tested but not yet
run on their hardware; phase 4 (web player) is in, without ASS and PGS drawing yet. `shared.md` says
what other jobs can use and how the branch can merge to main early.

| File | What |
|---|---|
| `decisions.md` | The owner's answers to the design questions |
| `shared.md` | What a convert job and the quality check can call; Atmos; merging to main early |
| `api.md` | Contract draft 1: the session and segment API all clients follow |
| `admin.md` | Everything an admin does, for an app: routes, fields, errors, events, settings |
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
- The contract (`api.md`) as version 1, not frozen yet: it is frozen after the Apple app has used it.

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
2. **Engine and remux. Done.** Sessions, media tokens, playlists from the index, segments cut by us
   from ffmpeg's fragmented MP4, waiting without polling, throttling by not reading ffmpeg, exact
   seeks, no gap at the start (the video keeps its edit list), renditions shared between sessions in a
   cache with its size cap.
3. **Transcode. Built.** One command builder (`command.rs`) for play and convert; software,
   VideoToolbox (measured), Quick Sync, VAAPI, NVENC (arguments tested, hardware not yet run);
   tone mapping (GPU, tonemapx, zscale, basic); a fixed grid with a one-second first segment and
   forced keyframes, checked to give the same frames after a seek; a hardware run that fails falls
   back to software; subtitles as WebVTT renditions and files, ASS and PGS as files, burn-in when the
   client cannot draw them; Atmos-aware audio. The Docker image carries jellyfin-ffmpeg. Still to do:
   runs on Quick Sync and VAAPI (the NAS, with permission), HDR kept as HDR (HEVC 10-bit) tested on an
   HDR client.
4. **Web player and home. Built.** Player page, Play on title and episode pages, sound, subtitles
   (WebVTT from the stream; ASS drawn by JASSUB and PGS by libpgs in the page, loaded only when
   chosen), quality, info panel, Up next; a watch-first home (Continue watching, Next up, Recently
   added, a row per library); each person chooses their home page in My settings (users start on
   the watch-first one, admins on the server's); per-library access and the limit outside the home on
   the Users screen. Still to do: fonts attached to MKV files for ASS, trickplay pictures (0.2.x).
5. **Several streams and measuring. Built; level with Jellyfin under load (`measurements.md` 12).** A
   budget measured at start (`streaming.max_conversions` overrides it), a cost per stream by the
   picture it makes, admission reserved at once (a lower quality, then 503 `server_busy`), earlier
   runs going on after a seek, preparing ahead while the machine has room
   (`streaming.idle_ahead_seconds`, 600 s), the viewer's run first, Jellyfin's x264 settings, a
   picture no larger than the bitrate and the screen need, short opening segments; Now playing for
   the admin on the Activity page. Still to do: runs on the reference NAS (with permission).
6. **0.2.0.** Native sign-in (device tokens, by password or a TV code) **built**; design tokens
   (`design-tokens.json`, made by `tools/design-tokens`) **built**; a watch-first home with every row a
   home should have and Play buttons for series and seasons (`home.md`) **built**. Contract version 1
   ships not frozen (frozen after the Apple app has used it). Library access checked end to end,
   libraries switched off for All libraries, a library selector on both homes and the Library page.
   Left: Quick Sync measured on the reference NAS (with permission; pre.3 measures a budget of 3
   there); HDR kept as HDR checked on an HDR screen.
   **In 0.2.0-pre.14:** going on by itself when playing fails, and skipping intro, recap and credits (`engine.md`, `api.md`), both
   **built**. **In 0.2.0-pre.15:** small pictures while seeking (`plan-preview-pictures.md`) and the library with sort, filters and
   letters (`plan-library.md`), both **built**; left of them: search by full text, filters by file.
   **In 0.2.0-pre.16:** the web player's own bar with the small pictures, checks and versions that go on after a stop (`engine.md`), **built**.
7. **First client:** `apple` (iPhone, iPad, Mac, Apple TV); its release is 1.0.0. Then the others in
   the order in `clients.md`.
