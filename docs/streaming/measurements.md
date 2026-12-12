# Measurements: ffmpeg on the development Mac

First run, 2026-12-11. Machine: Apple M6, 12 cores, 32 GB. ffmpeg 9.1 from Homebrew.
Sources were generated with ffmpeg test patterns plus noise (no real media):

| Source | Video | Audio | Subtitle | Length |
|---|---|---|---|---|
| A | H.264 High 1080p 23.976, 8 Mb/s, keyframe every 4 s | AAC stereo | SRT | 60 s |
| B | H.264 High 1080p, keyframe every 10 s | DTS 5.1 1.5 Mb/s | ASS | 60 s |
| C | AV1 10-bit 1080p (SVT-AV1), 5 Mb/s | AC-3 5.1 | none | 60 s |
| D | HEVC Main 10 2160p, HDR10 (PQ, BT.2020), 20 Mb/s | E-AC-3 5.1 | SRT | 30 s |

Output in every test: HLS, fMP4 segments, 4 s target. "Speed" is media seconds per wall second.
"Cores" is (user + system CPU time) / wall time. First segment is the time from starting ffmpeg until
the playlist lists a segment (polled every 5 to 10 ms).

Noise makes the pictures harder to encode than test patterns, but these are still synthetic. Real films
will be slower to encode. Treat the numbers as relative, not as promises.

## 1. Is ffmpeg single threaded?

No, not on this build. Every heavy stage spreads over most of the 12 cores:

| Stage | 1 thread | Default threads | Cores used |
|---|---|---|---|
| Decode H.264 1080p | 10.0x | 52.6x | 7.1 |
| Decode HEVC 10-bit 4K | 1.5x | 11.4x | 9.1 |
| Decode AV1 10-bit 1080p (dav1d) | 13.0x | 35.7x | 4.1 |
| Scale 4K to 1080p (with decode) | 7.6x | 9.5x | 9.5 |
| Encode x264 veryfast 1080p 8 Mb/s | 2.3x | 14.3x | 9.6 |
| Encode x264 veryfast, 2 / 4 threads | 5.1x / 6.9x | | 2.6 / 3.7 |
| Full transcode A to H.264 1080p HLS | 1.8x (threads=1) | 7.2x | 6.5 |

What stays serial: the HLS muxer, audio encoding (cheap: DTS 5.1 to AAC runs at 167x), the per-frame
hand-off between stages, and the software tone-mapping chain, which is mostly limited by single-precision
float conversion (2.5x at 8 cores). The impression that ffmpeg is single threaded likely comes from older
releases, from x264 or filters run with one thread, or from one process per stream. ffmpeg 7 and later run
each demuxer, decoder, filter graph and encoder in its own thread.

Where the time goes in a software 1080p transcode (A): decode about 1.1 s per minute of media, encode
about 4.2 s per minute; the rest is contention between them. The encoder is the cost; the decoder is not.

## 2. Remux (video copied, container changed)

| Test | First segment | Speed | Cores |
|---|---|---|---|
| A, all streams copied | 110 ms | 460x | 0.6 |
| D 4K HEVC HDR, copied (hvc1 tag) | 59 ms | 430x | 0.6 |
| B, video copied, DTS to AAC stereo | 158 ms | 128x | 1.4 |
| C AV1, copied | 52 ms | 1000x | 0.5 |

A remux costs nothing next to a transcode. Segments can only start on the source's keyframes: source B
(keyframe every 10 s) gives 10 s segments, not 4 s. The playlist for a remux must therefore be built from
the source's real keyframe positions.

## 3. Transcode

| Test | First segment | Speed | Cores |
|---|---|---|---|
| A to H.264 1080p 8 Mb/s, x264 veryfast | 741 ms | 7.2x | 6.5 |
| A to H.264 1080p, VideoToolbox decode and encode | 531 ms | 14.7x | 0.3 |
| A to H.264 720p 4 Mb/s, x264 veryfast | 462 ms | 15.2x | 8.7 |
| A to H.264 720p, VideoToolbox (scale on GPU) | 418 ms | 21.8x | 0.4 |
| C AV1 to H.264 1080p, x264 | 523 ms | 10.5x | 8.3 |
| C AV1 to H.264 1080p, VideoToolbox encode | 417 ms | 15.1x | 2.7 |
| D 4K HDR to 1080p H.264, x264, no tone mapping (wrong colours) | 1152 ms | 6.1x | 9.1 |
| D 4K HDR to 1080p SDR H.264, VideoToolbox tone map (scale_vt) | 617 ms | 13.3x | 0.3 |
| D 4K HDR to 1080p SDR H.264, software tone map + x264 | 2383 ms | 2.5x | 8.2 |

## 4. Start-up costs

| Step | Time |
|---|---|
| ffprobe of a file (streams and format) | 18 to 60 ms |
| ffmpeg start, open, first decoded frame | 70 ms |
| ffmpeg start, first frame encoded, x264 | 87 ms |
| ffmpeg start, first frame encoded, VideoToolbox | 160 to 175 ms |
| First segment with a 4 s first segment, x264 | 530 to 740 ms |
| First segment with a 1 s first segment then 4 s (hls_init_time 1), x264 or VideoToolbox | 260 to 310 ms |
| First segment, 2 s segments | 475 ms |

A short first segment halves the wait. The first segment's length, not ffmpeg's start-up, decides
how long the first picture takes.

## 5. Seeking (ffmpeg restarted at 40 s)

Three runs each; spread under 40 ms.

| Test | First segment after restart |
|---|---|
| Remux | 50 ms |
| x264 1080p | 585 to 625 ms |
| VideoToolbox 1080p | 612 to 622 ms |
| 4K HDR to 1080p SDR, VideoToolbox | 639 to 678 ms |

Restarting ffmpeg for a seek is cheap. What makes seeking slow in Jellyfin and Plex is waiting, wrong
segment numbering after the restart, and playlists that do not match the real cuts (see `smoother.md`).

## 6. Several streams at once

N copies of the A to H.264 1080p transcode started together:

| Streams | x264: each / total | VideoToolbox: each / total |
|---|---|---|
| 1 | 10.2x / 10.2x | 14.8x / 14.8x |
| 2 | 5.4x / 10.8x | 6.0x / 11.9x |
| 4 | 2.8x / 11.4x | 3.0x / 11.9x |
| 8 | 1.5x / 11.9x | 1.5x / 11.9x |

The machine has a fixed budget of about 12x real time of 1080p transcoding, whether on the CPU or on the
media engine. With throttling (each stream only needs 1x once its buffer is full) that is about 11
simultaneous 1080p transcodes, or hundreds of remuxes. The hardware encoder frees the CPU (0.3 cores
per stream) but does not add capacity on this Mac.

## 7. What this ffmpeg build cannot do

Homebrew's ffmpeg 9.1 has no libass (no ASS burn-in), no zimg (no `zscale`, the usual tone-mapping
path) and no libplacebo. The Debian ffmpeg in the Docker image has no Intel media driver for Quick Sync.
AlphaReign will have to ship an ffmpeg build of its own or depend on a known one. See question 3.

## 8. The reference NAS (read only, nothing run)

Celeron J4125, 4 cores, no AVX or AVX2 (software x264, x265 and dav1d fall back to slow paths), Intel
UHD 600 with Quick Sync (hardware decode H.264, HEVC 8 and 10-bit, VP9; no AV1; H.264 and HEVC encode),
7.6 GB memory with about 3.6 GB free and swap in use, and a busy download stack beside it. Expectation,
to be measured there later with permission: Quick Sync end to end is the only workable transcode path,
AV1 sources will be slow, and a RAM disk for segments is not affordable.

## 9. AlphaReign against Jellyfin in a browser (second run, 2026-12-11)

`tools/bench` plays the same generated files with the same player (hls.js 1.7.5 in headless Chrome
158, a new browser for each run) against AlphaReign (branch `streaming`, native on the Mac, port 8383)
and Jellyfin 12.4 with jellyfin-ffmpeg 8.1.3 (Docker on the same Mac, port 8096). Files: 1080p H.264,
6 Mb/s, keyframes 2 to 5 s apart, B-frames. "Remux" has AAC, "Dts" DTS 5.1 (both servers copy the
video and convert the sound to AAC stereo), "Direct" is an MP4 both send as it is, "Long" is 20 minutes
with AAC. The browser asks for H.264 and AAC stereo in MP4 from both, in each server's own terms.
Each run: Play, 4 s of playing, then seeks to 90, 30, 150 and 60 s (600, 120, 1100 and 300 s on Long),
3 s of playing after each. Timings are in the page (Play click to the first picture shown; seek to the
first picture at the new place).

Three-minute files, 5 runs each:

| File | Server | First picture, median (range) | Seek to picture, median (worst) | Stalls |
|---|---|---|---|---|
| Remux | AlphaReign | 278 ms (271-395) | 15 ms (43) | 0 |
| Remux | Jellyfin | 341 ms (308-475) | 12 ms (60) | 0 |
| Dts | AlphaReign | 253 ms (226-276) | 16 ms (47) | 0 |
| Dts | Jellyfin | 343 ms (315-351) | 11 ms (54) | 0 |
| Direct | AlphaReign | 151 ms (134-275) | 13 ms (35) | 0 |
| Direct | Jellyfin | 157 ms (149-310) | 19 ms (96) | 0 |

Twenty-minute file, 3 runs each:

| | AlphaReign | Jellyfin |
|---|---|---|
| First picture, median | 328 ms | 326 ms |
| Seek to picture, median (worst) | 84 ms (115) | 58 ms (65) |
| Written to disk after 4 s of playing | 158 MB | 927 MB (the whole film) |
| Stalls | 0 | 0 |

What this shows, and what it does not:

- Remux starts 60 to 90 ms sooner on the three-minute files (about a quarter), the same on the long
  one. Direct play is the same.
- On this Mac Jellyfin remuxes a whole film in about a second (no throttling: it is off by default and
  forced off since 2025), so its seeks are reads of finished files. Ours restart ffmpeg at the
  keyframe when the place is not made yet: 84 ms against 58 ms. On a slower disk or CPU (the NAS),
  Jellyfin cannot finish ahead and must restart too, which is where its seek stalls are reported; that
  is the next comparison to make.
- Jellyfin wrote the whole film (927 MB) for 4 s of watching; AlphaReign wrote what it had prepared
  ahead (2 minutes plus what the player buffers). With ten viewers of 4K remuxes that is the difference
  between filling the cache disk and not.
- One notice remains on our side: hls.js steps over a 0.18 s gap at the very start of a remux. It costs
  no stall; it is to be removed.
- Fairness: Jellyfin runs in Docker, which reads the files through the virtual machine's file sharing;
  AlphaReign runs natively. The difference is small for files read at hundreds of MB per second, but
  the next runs put AlphaReign in Docker as well.

## Still to measure

- The same runs on the NAS (only with the owner's permission), and in Docker on this Mac with a CPU
  limit as a stand-in.
- Seeks into a long film before it is prepared, on a disk slow enough to show the difference.
- Real-world shaped files: Dolby Vision, PGS and ASS subtitles, several audio tracks.

## 10. Third run: like for like in Docker, and transcodes (2026-12-11)

Three servers on this Mac, same generated files, same player (hls.js 1.7.5, headless Chrome 158), a new
browser and an empty stream cache for every run, three runs each:

- AlphaReign native (VideoToolbox for converting), port 8383;
- AlphaReign in its Docker image (jellyfin-ffmpeg 8.1.3, software, as Jellyfin), port 8384;
- Jellyfin 12.4 in Docker (jellyfin-ffmpeg 8.1.3, software), tone mapping switched on.

New file "Hdr": 3 minutes of HEVC 10-bit HDR10 1080p with AAC. The browser asks for H.264 only, so
both servers convert it to H.264 1080p SDR with tone mapping.

| File | Server | First picture, median (range) | Seek to picture, median (worst) | Seek to playing, median (worst) | Stalls |
|---|---|---|---|---|---|
| Remux | AlphaReign native | 262 ms (252-266) | 13 ms (43) | 261 ms (286) | 0 |
| Remux | AlphaReign Docker | 239 ms (237-242) | 17 ms (50) | 261 ms (295) | 0 |
| Remux | Jellyfin | 316 ms (312-346) | 16 ms (224) | 262 ms (476) | 0 |
| Dts | AlphaReign native | 202 ms (198-209) | 12 ms (40) | 259 ms (287) | 0 |
| Dts | AlphaReign Docker | 238 ms (234-240) | 16 ms (50) | 261 ms (289) | 0 |
| Dts | Jellyfin | 332 ms (321-1128) | 10 ms (215) | 260 ms (463) | 0 |
| Direct | AlphaReign Docker | 135 ms (128-168) | 22 ms (37) | 266 ms (272) | 0 |
| Direct | Jellyfin | 149 ms (141-174) | 21 ms (38) | 269 ms (282) | 0 |
| Long remux | AlphaReign Docker | 243 ms (240-245) | 98 ms (118) | 345 ms (364) | 0 |
| Long remux | Jellyfin | 320 ms (319-345) | 61 ms (72) | 311 ms (326) | 0 |
| **Hdr transcode** | AlphaReign native (VideoToolbox) | 539 ms (539-545) | 870 ms (935) | 1115 ms (1189) | 0 |
| **Hdr transcode** | AlphaReign Docker (software) | **559 ms** (558-569) | 586 ms (779) | 837 ms (1026) | 0 |
| **Hdr transcode** | Jellyfin (software) | 1067 ms (1052-3385) | **49 ms** (2733) | **297 ms** (3329) | 0 |

Written to disk after 4 s of playing: the same for the 3-minute remuxes (about 140 MB: both make
the whole file within seconds); 156 MB against 927 MB on the 20-minute file; 47 MB against 50 MB on
the transcode. Processor at 4 s of a transcode: 948 % against 842 % of a core (both encode ahead as
fast as they can at the start).

What this shows:

- **Starting a transcode: twice as fast as Jellyfin** (559 against 1067 ms in Docker, like for like).
  Two changes made it: a one-second first segment, and handing a segment on the moment its last
  fragment is read (before, a segment waited until the next one was written, which doubled the wait).
- **Starting a remux: about 25 % faster** (239 against 316 ms in Docker; 202 to 262 ms native).
- **Seeking in a transcode: Jellyfin is faster in the usual case, we are faster in the worst case.**
  Jellyfin encodes ahead at full speed without throttling, so most seek targets in a three-minute
  file are already made (49 ms); when they are not, it waits up to 2.7 s. AlphaReign restarts ffmpeg
  at the target and has the first three-second segment in about 0.6 s, every time, but does not yet
  keep making what lies behind the old position. Next: keep the old run going when a seek jumps
  backwards inside what will be needed, and prepare further ahead while the machine is idle.
- **VideoToolbox** starts as fast as software for the first picture but its seeks are slower here
  (870 ms): the encoder's own start-up (about 170 ms measured before) and its rate control waiting
  for the forced keyframe. To look into; on the NAS, Quick Sync is the path that matters.
- Before these fixes the hardware run failed on every VideoToolbox transcode and fell back to
  software (colour flags on GPU frames); the fallback worked, which is how it was noticed.

Not yet measured: several streams at once, HDR kept as HDR on an HDR client, subtitles burned in,
Quick Sync and VAAPI (they need the NAS or another Intel machine).

## 11. Fourth run: seeks into transcodes, several streams, 4K (2026-12-11)

Same harness and machine. AlphaReign native (VideoToolbox) and in its Docker image (software, the
same jellyfin-ffmpeg 8.1.3 as Jellyfin), Jellyfin 12.4 in Docker with tone mapping on. Empty caches
before every run.

**Changes measured:** earlier ffmpeg runs go on after a seek (up to three per stream) and fill in;
the run serving the viewer goes first while it has fewer than three segments ready for them;
transcodes prepare ten minutes ahead while the machine has room; VideoToolbox without `-realtime`
(it paced the encoder: 3 s of picture every 360 ms instead of every 210 ms).

### Seeking in a transcode (HEVC 10-bit HDR to H.264 SDR, 3 minutes, seeks to 90, 30, 150, 60 s)

| | First picture | Seek to picture, the 12 seeks (median) | Stalls |
|---|---|---|---|
| AlphaReign native, before this run | 539 ms | median 870 ms | 0 |
| AlphaReign native, now | 419-541 ms | 785, 36, 598, 22 / 991, 22, 741, 22 / 798, 33, 734, 35 (median about 320 ms) | 0 |
| AlphaReign Docker, now | 549-566 ms | 842, 21, 1169, 38 / 905, 22, 827, 22 / 922, 23, 837, 21 (median about 430 ms) | 0 |
| Jellyfin | 950-972 ms | 1125, 43, 40, 37 / 1120, 42, 40, 41 / 1115, 37, 38, 50 (median about 42 ms) | 0 |

Seeks back (to 30 and 60) now find their place made, as Jellyfin's do. The seek to 150, after the
jump to 90, still misses for us (600 to 1200 ms) and hits for Jellyfin: on a three-minute file
Jellyfin's single run from 90 is at 150 seven seconds later, ours shares the machine with the run
filling in behind. Not level yet on this file; four ways of sharing were tried and measured, the one
kept is the best of them.

### Seeking in a long film being transcoded (20 minutes at 4 Mb/s, seeks to 600, 120, 1100, 300 s)

The case of a real film, where no server has the place made ahead.

| | First picture | Seeks (2 runs) | Stalls |
|---|---|---|---|
| AlphaReign Docker | 442-444 ms | 548, 478, 487, 400 / 539, 590, 598, 334 (median about 515 ms) | 0 |
| AlphaReign native | 531-540 ms | 782, 838, 924, 523 / 856, 861, 929, 502 | 0 |
| Jellyfin | 740-1017 ms | 960, 19, 630, 597 / 1355, 970, 1058, 902 (median about 930 ms) | 0 |

(The harness labelled Jellyfin's runs "remux" by its reasons; its processor use, 860 to 1000 %, shows
it was converting.)

### 4K HDR (2 minutes, converted to 4K H.264 for the browser)

| | First picture | Seeks | Stalls per run |
|---|---|---|---|
| AlphaReign native | 770-884 ms | 2.8 s, 3.9-6.0 s | 2 |
| AlphaReign Docker | 1.18-1.20 s | 3.1-3.2 s, 1.8-3.8 s | 0-1 |
| Jellyfin | 2.46-2.55 s | 3.2 s, 0.75-0.99 s | 0 |

### Several viewers at once (`ar-bench load`, Docker, software, 60 s each)

Each viewer has a slightly different bitrate limit, so each gets their own stream. Stall = a segment
arrived after it was needed.

| Viewers | AlphaReign: stalled viewers, total stall, slowest start | Jellyfin |
|---|---|---|
| 4 × 1080p HDR | 0, 0 s, 0.9 s | 0, 0 s, 2.4 s |
| 8 × 1080p HDR | 8, 7.3 s, 2.0 s | 0, 0 s, 4.6 s |
| 12 × 1080p HDR | 12, 35 s, 4.2 s (1 failed) | 10, 45 s, 11.5 s |
| 16 × 1080p HDR | 16, 31 s, 8.4 s (5 failed) | 14, 163 s, 39 s (2 failed) |
| 2 × 4K HDR | 2, 0.8 s | 0 |
| 3 × 4K HDR | 3, 4.9 s | 0 |
| 4 × 4K HDR | 4, 7.2 s | 0 |
| 5 × 4K HDR | all failed (404) | 0, 5.8 s slowest start |

When everyone watches the same file at the same quality, AlphaReign makes it once and shares it:
8 viewers started in 370 ms each against Jellyfin's 4.5 s, without stalls on either.

**This Mac holds, without a stall:** AlphaReign 4 different 1080p HDR conversions and no 4K at once;
Jellyfin 8 and 5. Jellyfin is ahead here. Likely causes, to be confirmed next: every one of our
streams prepares ten minutes ahead at full speed (the "room" test counts runs, not their cost), so
the streams that are short wait behind streams that are far ahead; and the 4K output (H.264 at
2160p, 20 Mb/s) is heavier than it needs to be for a browser. With admission switched on, every
start was refused, because viewers of the run before that failed were still counted (the load client
did not end a failed viewer's session): the admission test has to be done again.
