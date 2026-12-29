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

## 12. Fifth run: load, admission, seeks (2026-12-11)

Same Mac (12 cores; Docker given 12 CPUs and 7.7 GB), both servers in Docker with the same
jellyfin-ffmpeg 8.1.3, software encoding, empty caches before every run. `ar-bench load` now also
records when each viewer's last segment came (`endMs`), and counts viewers the server turned away
(`refused`) apart from failed ones.

### The cause of the load gap

The guess from the fourth run (every stream races ten minutes ahead) was measured and rejected:
with 8 viewers of the 1080p HDR file, preparing 600 s ahead and 0 s ahead gave the same result
(8 of 8 stalled, 7.2 s and 7.3 s), and half way through no stream had anything ready ahead of
its viewer. The causes found instead:

1. **The x264 settings.** Jellyfin's ffmpeg log shows `-preset veryfast -crf 23 -maxrate -bufsize`
   with `subme=0:me_range=16:rc_lookahead=10:me=hex:open_gop=0`. We used the plain `veryfast`
   preset at a fixed bitrate. We now use the same settings.
2. **The 4K picture size.** For an 8 Mb/s limit Jellyfin makes 1080p from a 4K file; we made
   2160p. The size is now the largest step (2160, 1440, 1080, 720, 480, 360) whose bitrate fits
   the limit, and no larger than the screen the player reports (`displayHeight`).
3. **The opening segments.** After 1 and 2, both servers made 61 s of video for 8 viewers in
   about the same time (ours 31-33 s, Jellyfin's 33-35 s), yet all our viewers still stalled once,
   at the start: playing starts after the first segment (1 s), and the next one was 3 s long, so
   it came in time only if the stream was made at three times real time. Converted streams now
   open with four segments of 1 s and three of 2 s, then 3 s; 1.25 times real time is enough.

Tried and dropped: under load, holding a segment a viewer waited for until 2 s more were ready.
It made 7 × 4K worse (2.2 s of stall became 10.6 s), as every short wait became a long one.

### Several viewers at once, now (60 s each, no admission)

| Viewers | AlphaReign: stalled viewers, total stall, slowest start | Jellyfin |
|---|---|---|
| 8 × 1080p HDR | 0, 0 s, 1.5 s | 0, 0 s, 4.5 s |
| 12 × 1080p HDR | 5, 1.2 s, 2.3 s | 2, 14.2 s, 37 s |
| 5 × 4K HDR | 0, 0 s, 1.7 s | 0, 0 s, 4.5 s |
| 7 × 4K HDR (two runs each) | 2, 0.7 s, 2.5 s / 1, 0.02 s, 2.7 s | 1, 0.06 s, 8.6 s / 0, 0 s, 7.7 s |

**This Mac holds, without a stall:** AlphaReign 8 different 1080p HDR conversions and 5 to 7 4K
at once; Jellyfin the same (8; 5 to 7). At 7 × 4K both are at the edge. Our first picture under
load comes in a third of Jellyfin's time (7 × 4K: 2.25 s median against 6.9 s).

### Admission (budget measured at start: 10 or 11 conversions of 1080p, it varies by one)

The cost of a conversion was recalibrated from these measurements: the picture made counts 1 per
1080p, and decoding and tone mapping 0.1 each per 1080p of source (4K HDR to 1080p = 1.8,
1080p HDR = 1.2). Before, decoding counted 0.3 and tone mapping 0.2 (4K HDR = 3.0), which let in
only 3 × 4K. Admission now also reserves the work at once: viewers who started together all saw
the same room, and 8 × 4K were let in (and two ffmpeg runs died for memory).

| Test | What the viewers got |
|---|---|
| 10 × 4K HDR, budget 10 | 5 played 1080p without a stall; 5 got 503 `server_busy` |
| 12 × 1080p HDR, budget 10 | 8 played 1080p without a stall; 4 got 503 `server_busy` |
| 3 × 1080p HDR, budget set to 2 | 1080p; 720p with the reason `server_busy`; 503 `server_busy` |

A viewer over the budget gets a lower quality when one fits and the quality was left to the
server (`auto`), else a 503 with the code `server_busy`. The web player now says so in words and
offers "Try again".

### Seeking in a transcode, again (the same tests as section 11)

| | First picture | Seeks to 90, 30, 150, 60 s | Median |
|---|---|---|---|
| AlphaReign Docker, 3 runs | 449-452 ms | 691, 35, 46, 30 / 828, 20, 50, 41 / 929, 20, 43, 28 | about 40 ms |
| Jellyfin, 2 runs | 930-1783 ms | 915, 33, 28, 38 / 1022, 35, 41, 34 | about 36 ms |

The seek to 150 s now finds its place made, as Jellyfin's does: the lighter x264 settings make the
run from 90 s fast enough. Level on this file; the first seek (beyond what is made) and the first
picture are quicker here.

| Long film at 4 Mb/s, seeks to 600, 120, 1100, 300 s | First picture | Seeks | Median |
|---|---|---|---|
| AlphaReign Docker, 2 runs | 445-446 ms | 399, 14, 594, 270 / 370, 13, 488, 286 | about 330 ms |
| Jellyfin, 2 runs | 649-857 ms | 865, 18, 637, 332 / 933, 1498, 1134, 908 | about 890 ms |

The long-film lead is kept (it was 515 against 930 ms). One of our long runs logged a 404 for one
segment without a stall, at the end of the run; most likely a request still open when the harness
ended the session, not yet confirmed.

## 13. Sixth run: the owner's first plays on the reference NAS, and the 404 (2026-12-12)

**Read from the NAS (log, cache folder and database, read only; nothing was started there).**
0.2.0-pre.2, Celeron J4125, Quick Sync passed in. Two plays:

| Play | File | How it was sent | Pieces made |
|---|---|---|---|
| 1 | Film, H.264 1080p, E-AC-3 5.1 | Repackaged; the picture copied, the sound converted to AAC | 57 segments in 40 s |
| 2 | Episode, HEVC 10-bit 1080p, AAC stereo, ASS subtitles | Repackaged; picture and sound copied | 120 segments in 42 s |

No conversion ran, so Quick Sync made nothing yet. The log has no times for the first picture or
seeks (only conversions write a line). Found:

- The first play waited 5.8 s for the ffmpeg test, though a repackage needs no encoder. Fixed: the
  test runs when watching is switched on, and only a conversion waits for it.
- The budget of 2 comes from a test that draws 1080p test pictures on the processor and converts
  them to NV12 there before Quick Sync sees them; on a Celeron that drawing is likely the limit. A
  real conversion on that path decodes, scales and encodes on the GPU. The test now loops six drawn
  frames. On this Mac the same change moved VideoToolbox from 7 to 8. Not yet measured on the NAS.
- Both resume points were 0: the player read the time after hls.js had let go of the video. Fixed.
- The copied HEVC was tagged `hev1` while the playlist says `hvc1` (Chrome plays it, Apple players
  need `hvc1`). Fixed.

**The 404 at the end of a long-film run:** the bench page ended the session and only then stopped
hls.js, so a segment asked for in between was refused (by design, the session was gone). The page
now stops loading first. Three runs of the long film after the change (native, VideoToolbox): no
404; first picture 419-431 ms; seeks 395-935 ms; no stalls.

## 14. The owner's first Quick Sync conversions (2026-12-12, read from the NAS log)

0.2.0-pre.4 tested ffmpeg at start and measured a budget of 2 (pre.3 had measured 3: the test
still varies on that machine). The owner played a 4K HEVC HDR10 film (21.6 Mb/s) at home; it was
converted with Quick Sync, with the reason `server_busy`: the browser could take 4K, a 4K
conversion costs 4.8 against a budget of 2, and admission went straight to 720p. Admission now
steps down one size at a time (1440, 1080, 720) and takes the first that fits: on this Mac, with
the budget set to 2, the 4K HDR test file now gets 1080p (before: 720p); with room it still gets
2160p. Whether a budget of 2 is right for the J4125 is still to be measured there.

## 15. Quick Sync on the reference NAS (Celeron J4125, 2026-12-12)

Run by iris in the container, nobody watching, jellyfin-ffmpeg 8.1.3, everything to null:

| Test | Frames a second | Speed |
|---|---|---|
| Encoder test as in pre.4 (1080p frames drawn on the processor), 600 frames | 130 | |
| Encoder test as on main (six frames looped), 600 frames | 138 | |
| Real 1080p HEVC 10-bit to H.264, all on the GPU, 60 s | 127 | 5.3x |
| Real 4K HDR10 to 1080p SDR with tone mapping, all on the GPU, 60 s | 55 | 2.3x |

What follows from it:

- The test is not far from the real path (127 against 138, 0.92). The budget swung between 2 and 3
  because the start-up test was short (180 frames, 1.4 s, with a start-up of about a second taken
  off) and ran beside downloads and imports; the line between 2 and 3 was at 144 frames a second.
- Old rule: frames a second / 24 / 2, half kept for decoding: 2 (or 3). On an Intel GPU decoding is
  on the GPU and already in the real figure, so the rule there is now: test × 0.92 / (24 × 1.2), a
  fifth to spare so a stream keeps ahead of its viewer: 138 → **4**. Other machines keep the old rule.
- The test now runs 600 frames twice on a hardware encoder, and the best of the last five tests with
  the same ffmpeg and hardware is used (`streaming-throughput.json` in the data folder): a busy start
  only slows a test down, so it no longer lowers the budget.
- Cost on an Intel GPU: 1 for each 1080p made, 0.3 for each 1080p of source past the first, 0.1 for
  each 1080p tone mapped: 4K HDR to 1080p = 2.3 (127 / 55 measured), to 1440p 3.08, to 2160p 5.3,
  to 720p 1.74; 1080p to 1080p 1.0. Elsewhere the Docker-measured cost stays (4K HDR to 1080p 1.8).

## 16. Dolby Vision Profile 5 on the reference NAS

Measured in December 2026 with the owner's word, on the Celeron J4125 of section 15 with nobody
watching. A Profile 5 film has no picture an ordinary screen can show; it is decoded and its colours
are made on the processor (`tonemapx`), and only the encoder runs on the GPU. The question was at
which size that keeps up with watching. 1 is the speed of watching.

| Run | 1080p source (an episode, 60 s) | 4K source (a film, full range, 15 s) |
| --- | --- | --- |
| to 1080p, VA-API encoder | 0.891 | not run |
| to 720p, VA-API encoder | 1.48 | 0.647 |
| to 480p, VA-API encoder | 2.19 | 0.747 |
| to 720p, libx264 | 1.25 | not run |
| decoding only | 4.01 | not run |

No run gave an error. What follows from it:

- A 1080p source keeps up from 720p down. The server begins there when its start-up test says that tone
  mapping on the processor is slow, and stays there.
- A 4K source keeps up at no size. Going from 720p to 480p, with less than half the pixels to map and
  encode, gains only 15%: reading the film is the brake.
- So a Profile 5 source larger than 1080p gets one short try at 480p on such a machine, inside the
  start: the first pieces are made, and 5 seconds of work after the first piece decide. At 0.747 the
  sentence comes after about 10 s from the beginning of a film (measured with an ffmpeg held to that
  speed) and about 12 s from the middle, where the pieces are longer (calculated), plus the time the
  disk takes to open the file. Before, the viewer went through 720p and 480p, each judged after 20 s
  of work and at the next look of the housekeeping: 1 to 1.5 minutes (calculated).
- What a try taught holds for an hour, for films with as many pixels or more. Then there is a real try
  again: nothing is refused for what it is.

The commands, in the container, with `F` the path of the film (for the 4K film `-t 15`, 720 and 480):

```sh
FF=/usr/lib/jellyfin-ffmpeg/ffmpeg
IN="setparams=color_primaries=bt2020:color_trc=smpte2084:colorspace=bt2020nc"
TM="format=yuv420p10le,tonemapx=tonemap=bt2390:desat=0:peak=100:t=bt709:m=bt709:p=bt709:format=yuv420p"
for H in 1080 720 480; do
  echo "== $H, encoded by VA-API"
  timeout 240 $FF -hide_banner -benchmark -init_hw_device vaapi=va:/dev/dri/renderD128 -filter_hw_device va \
    -ss 600 -t 60 -i "$F" -map 0:v:0 -vf "$IN,scale=w=-2:h=$H,$TM,format=nv12,hwupload" \
    -c:v h264_vaapi -b:v 4M -f null - 2>&1 | grep -E "speed=|bench|rror" | tail -3
done
echo "== 720, decoding only"
timeout 240 $FF -hide_banner -benchmark -ss 600 -t 60 -i "$F" -map 0:v:0 -f null - 2>&1 | grep -E "speed=" | tail -1
echo "== 720, encoded by the processor"
timeout 240 $FF -hide_banner -benchmark -ss 600 -t 60 -i "$F" -map 0:v:0 -vf "$IN,scale=w=-2:h=720,$TM" \
  -c:v libx264 -preset veryfast -crf 23 -f null - 2>&1 | grep -E "speed=|rror" | tail -2
```

## 17. HDR to SDR on the graphics chip: brightness

The chip's own tone mapping (`tonemap_vaapi`) gave pictures that were too dark on the reference NAS. Mean brightness
of the same five pictures, 0 to 255, December 2026:

| | 1 | 2 | 3 | 4 | 5 |
| --- | --- | --- | --- | --- | --- |
| Reference (`tonemapx`, on the processor) | 88 | 66 | 52 | 122 | 165 |
| The chip, before | 52 | 35 | 29 | 83 | 137 |

That is 17 to 47 % too dark. The start-up test now sends 16 grey steps through the chip, compares them with the reference
below and, when they are too dark, chooses the brightness and contrast (`procamp_vaapi` before the tone mapping) that come nearest.
Black that becomes grey counts double. The start log says what was chosen (`lift`) and how far it still is (`brightness_off`).

- The first search went from step to step and stopped where no neighbour was better. On the NAS itself that was `b=16 c=1`, 5.0 off
  (21.3 before), not the 3.0 of `b=22 c=0.95`. Now the first picture says how the chip bends every grey step. From that every lift is
  reckoned, the most promising ones are measured, and what the reckoning missed corrects it for the lifts nearby. At most 14 tries, it was 19.
- Films without light data (`hdr10-plain`) got the same lift before too, only the log did not say so. They are now measured by
  themselves, with a clip of their own: one try more when the same lift does for them.

- Right values, in 8-bit video levels: 16 23 31 40 51 63 78 96 118 142 166 188 207 222 232 235.
- The development Mac's chip (`scale_vt`) is 2.9 of 255 off on average and needs no lift.

Measured on the reference NAS on 2026-12-28 with nobody watching; the same for films of 1000 and 4000 nits:

| | 16 grey steps, black to white | Off on average |
| --- | --- | --- |
| Reference | 16 23 31 40 51 63 78 96 118 142 166 188 207 222 232 235 | |
| The chip, before | 16 16 16 20 28 39 50 64 81 101 124 152 184 209 217 229 | 23 |
| The lift chosen at first, `b=18 c=1` | 16 19 26 35 46 59 75 93 115 141 172 207 214 225 234 234 | 4.4 |
| Nearest of all, but black is 18: `b=26 c=0.9` | 18 22 30 40 50 63 77 94 113 136 163 194 210 217 228 234 | 2.6 |
| **The lift the server chooses, `b=22 c=0.95`** | 16 20 27 37 48 61 76 94 115 140 168 202 213 221 232 234 | 3.0 |

- Black stays black. One bright step is still too bright (202, not 188).
- The new search was tested with these numbers and with invented uneven chips, not yet on the NAS itself: its start log should say
  about 3 in `brightness_off`, for `hdr10` and `hdr10-plain`.
- The lift costs little: a 4K HDR10 film becomes 1080p H.264 at 2.42 times the speed of watching (`b=18 c=1`), 2.53 without it.
- Live H.264 gains nothing from `-compression_level 7`: 720p at 4 Mb/s has an SSIM of 0.95716 without it and 0.95727
  with it, at 9.3 and 9.7 times the speed of watching. It stays as it was.

The commands for the NAS, in the container, while nobody watches. The first line of numbers is the
reference, the second the chip as it was, then every lift the server tries: the nearest one to the reference with black
at 16 to 18 is right.

```sh
FF=/usr/lib/jellyfin-ffmpeg/ffmpeg; D=/tmp/ar-steps; mkdir -p $D
VA="-init_hw_device vaapi=va:/dev/dri/renderD128 -filter_hw_device va -hwaccel vaapi -hwaccel_output_format vaapi"
G="color=black:size=640x360:rate=24:duration=0.5,format=yuv420p10le,geq=lum='64+43.8*floor(X/40)':cb=512:cr=512"
HDR="hdr10=1:colorprim=bt2020:transfer=smpte2084:colormatrix=bt2020nc:master-display=G(8500,39850)B(6550,2300)R(35400,14600)WP(15635,16450)"
$FF -v error -y -f lavfi -i "$G" -c:v libx265 -x265-params "log-level=error:crf=4:$HDR""L(10000000,1):max-cll=1000,400" $D/1000.mkv
$FF -v error -y -f lavfi -i "$G" -c:v libx265 -x265-params "log-level=error:crf=4:$HDR""L(40000000,1):max-cll=4000,1000" $D/4000.mkv
SMALL="format=yuv420p,scale=16:2:flags=area"
TM="tonemap_vaapi=format=nv12:t=bt709:m=bt709:p=bt709"
steps() { head -c16 | od -An -tu1 | tr -s ' \n' ' '; echo; }
for N in 1000 4000; do
  echo "== $N nits"; printf 'reference  '
  $FF -v error -i $D/$N.mkv -vf "tonemapx=tonemap=bt2390:desat=0:peak=100:t=bt709:m=bt709:p=bt709:format=yuv420p,$SMALL" -frames:v 1 -f rawvideo - | steps
  printf 'chip       '
  $FF -v error $VA -i $D/$N.mkv -vf "scale_vaapi=format=p010,$TM,hwdownload,format=nv12,$SMALL" -frames:v 1 -f rawvideo - | steps
  for C in 1 1.1 1.2 1.3; do for B in 0 6 12 18 24; do
    printf 'b=%-2s c=%-3s ' $B $C
    $FF -v error $VA -i $D/$N.mkv -vf "scale_vaapi=format=p010,procamp_vaapi=b=$B:c=$C,$TM,hwdownload,format=nv12,$SMALL" -frames:v 1 -f rawvideo - | steps
  done; done
done
```

The finer values, measured on the NAS the same day (its 15 rows are in the test of `caps.rs`), after the lines above:

```sh
for C in 0.85 0.9 0.95; do for B in 18 20 22 24 26; do
  printf 'b=%-2s c=%-4s ' $B $C
  $FF -v error $VA -i $D/1000.mkv -vf "scale_vaapi=format=p010,procamp_vaapi=b=$B:c=$C,$TM,hwdownload,format=nv12,$SMALL" -frames:v 1 -f rawvideo - | steps
done; done
```

Speed with the lift, with `F` a 4K HDR10 film, and `B` and `C` the ones found:

```sh
for L in "" "procamp_vaapi=b=$B:c=$C,"; do
  echo "== ${L:-without}"
  timeout 240 $FF -hide_banner $VA -ss 600 -t 60 -i "$F" -map 0:v:0 -vf "scale_vaapi=w=-2:h=1080:format=p010,$L$TM" \
    -c:v h264_vaapi -b:v 8M -maxrate 8M -bufsize 16M -f null - 2>&1 | grep -E "speed=|rror" | tail -1
done
```

Whether live H.264 gains from `-compression_level 7`, with `F` an ordinary 1080p film (HEVC has it already). The one
with the higher SSIM at the same size is the better picture:

```sh
for L in "" "-compression_level 7"; do
  echo "== ${L:-as it is}"
  timeout 240 $FF -hide_banner -y $VA -ss 600 -t 60 -i "$F" -map 0:v:0 -vf "scale_vaapi=w=-2:h=720:format=nv12" \
    -c:v h264_vaapi $L -b:v 4M -maxrate 4M -bufsize 8M $D/a.mkv 2>&1 | grep -E "speed=|rror" | tail -1
  ls -l $D/a.mkv | awk '{print $5, "bytes"}'
  $FF -hide_banner -i $D/a.mkv -ss 600 -t 60 -i "$F" -lavfi "[1:v:0]scale=-2:720,format=yuv420p[r];[0:v:0]format=yuv420p[a];[a][r]ssim" -f null - 2>&1 | grep -o "All:.*"
done
rm -r $D
```

## 18. HLG to SDR on the reference NAS (measured 2026-12-28)

Result: the chip with stronger colours, live in 1080p. Measured with the commands below while the NAS was busy (load 6.5):

| Way | Grey, off | U, off | V, off | 4K to 1080p |
|---|---|---|---|---|
| Right (A) | `17 28 39 56 68 79 84 96 107 118 135 152 169 186 197 214` | `128 120 120 102 118 147 176 152` | `128 144 188 158 78 77 107 157` | |
| B, as it is; the chip asked for BT.709 is the same | 14.9 | 4.1 | 13.3 | |
| C, `b=6:s=1.4` | 19.9 | 8.8 | 6.8 | 1.22 |
| C, `b=0:c=0.95:s=1.4` | 9.4 | 7.4 | 7.5 | |
| C, `b=0:c=0.9:s=1.5` | 5.2 | 7.8 | 7.4 | |
| D, `b=35:c=0.6` | 11.0 | 7.0 | 14.1 | |
| E | no Vulkan on that chip | | | |
| `scale_vaapi` to nv12, then `procamp_vaapi` | as C | as C | as C | 2.06 (720p: 2.65) |

Green stays weaker than it should be, by about 20 in V; turning the hue by 5 does not help. The start-up test looks for the three
values by itself, with this film (`assets/hlg-colours.mp4`) and A as the goal, in at most 9 conversions of half a second. "Near" is grey
within 12 and colours within 10: at 8, as first planned, the best of this chip (7.4 to 7.8) would pass or fail by chance.

8 bits before the colours are changed: calculated for smooth areas (CIE94, a difference below about 2 is hard to see even side by side),
the largest step between two neighbouring shades:

| Area | As HLG in 8 bits | Colours changed in 8 bits | In 10 bits |
|---|---|---|---|
| Sky by day | 1.1 | 1.9 | 1.0 |
| Evening sky | 1.2 | 2.4 | 1.2 |
| Dark blue | 1.4 | 2.3 | 1.2 |
| Dark grey | 0.6 | 0.6 | 0.6 |
| Skin | 1.0 | 1.7 | 0.9 |

The steps of brightness stay as they were, so dark scenes do not get worse. Those of colour can go up by two instead of one, which can just
be seen in an even evening sky. So the test measures the way in 10 bits too, and it is used where it does 1.5 times the speed of
playing; on this NAS (1.22) it is not.

What was run to find this out:

Every way in the start-up test fails for HLG on the Celeron J4125: Quick Sync leaves the colours as they are, `tonemap_vaapi`
gives no picture, and `tonemapx` is too slow because every picture has to be copied out of the chip.

HLG was made so that an ordinary screen can show it. Calculated with the curve of section 17, the right SDR values of 16 even steps are
`16 33 49 65 81 97 114 130 146 162 179 196 211 224 232 235`, and the HLG picture as it is has
`16 30 45 60 74 89 104 118 133 147 162 177 191 206 220 235`. So no tone curve is needed: only the colours have to go from BT.2020 to
BT.709, and the picture may become a little brighter. Which filter of the chip does that is the question.

In the container, as one shell (`docker exec -it <container> sh`). A to E together take about 20 seconds and work on a film of half a
second and 640x360; F takes about 10 seconds. Nothing is written but one small file in `/tmp`.

First: is a film being converted now? If this prints a line, wait.

```sh
grep -l ffmpeg /proc/[0-9]*/comm
```

The test film (16 grey steps above, 8 colours below), and what reads it:

```sh
FF="nice -n 19 /usr/lib/jellyfin-ffmpeg/ffmpeg -hide_banner -nostdin"; D=/tmp/ar-hlg; mkdir -p $D
VA="-init_hw_device vaapi=va:/dev/dri/renderD128 -filter_hw_device va -hwaccel vaapi -hwaccel_output_format vaapi"
C() { echo "512+gte(Y,90)*($1*eq(floor(X/40),1)+$2*eq(floor(X/40),2)+$3*eq(floor(X/40),3)+$4*eq(floor(X/40),4)+$5*eq(floor(X/40),5)+$6*eq(floor(X/40),6)+$7*eq(floor(X/40),7))"; }
$FF -v error -y -f lavfi -i "color=black:size=640x360:rate=24:duration=0.5,format=yuv420p10le,geq=lum='if(lt(Y,180),64+58.4*floor(X/40),500)':cb='$(C -40 -60 -120 -70 60 160 90)':cr='$(C 50 160 90 -90 -90 -40 90)'" -c:v libx265 -x265-params log-level=error:crf=4:colorprim=bt2020:transfer=arib-std-b67:colormatrix=bt2020nc $D/hlg.mkv
look() { od -An -tu1 -v -w16 | awk 'NR==1{print "  grey",$0} NR==5{print "  U   ",$9,$10,$11,$12,$13,$14,$15,$16} NR==6{print "  V   ",$9,$10,$11,$12,$13,$14,$15,$16}'; }
END="format=yuv420p,scale=16:4:flags=area"
chip() { echo "$1"; $FF -v error $VA -i $D/hlg.mkv -vf "$1,hwdownload,format=nv12,$END" -frames:v 1 -f rawvideo - 2>&1 | look; }
```

A. What is right, made on the processor:

```sh
$FF -v error -i $D/hlg.mkv -vf "tonemapx=tonemap=bt2390:desat=0:peak=100:t=bt709:m=bt709:p=bt709:format=yuv420p,$END" -frames:v 1 -f rawvideo - | look
```

B. As it is now, and the chip asked for BT.709 colours:

```sh
chip "scale_vaapi=format=nv12"
chip "scale_vaapi=format=nv12:out_color_matrix=bt709:out_color_primaries=bt709:out_color_transfer=bt709"
chip "setparams=color_trc=bt2020-10,scale_vaapi=format=nv12:out_color_matrix=bt709:out_color_primaries=bt709:out_color_transfer=bt709"
```

C. The colours made stronger instead, which comes near it:

```sh
for S in 1.1 1.2 1.3 1.4; do chip "scale_vaapi=format=p010,procamp_vaapi=b=6:s=$S,scale_vaapi=format=nv12:out_color_matrix=bt709"; done
```

D. The chip's tone mapping told that the film is HDR10, with the contrast lowered to match:

```sh
for B in 35 45; do chip "scale_vaapi=format=p010,procamp_vaapi=b=$B:c=0.6,setparams=color_trc=smpte2084,tonemap_vaapi=format=nv12:t=bt709:m=bt709:p=bt709"; done
```

E. Whether the graphics chip can be used as a graphics card too (Vulkan), which has a right filter for HLG. No line but `ok` is good:

```sh
$FF -v error -init_hw_device vulkan=vk -f lavfi -i nullsrc=s=16x16 -frames:v 1 -f null - && echo ok
```

F. The speed of the longest way of B and C together, with `F` a 4K film in HLG, or any 4K HDR film when there is none (the speed is the same):

```sh
timeout 60 $FF $VA -ss 600 -t 15 -i "$F" -map 0:v:0 -vf "scale_vaapi=w=-2:h=1080:format=p010,procamp_vaapi=b=6:s=1.2,setparams=color_trc=bt2020-10,scale_vaapi=format=nv12:out_color_matrix=bt709:out_color_primaries=bt709:out_color_transfer=bt709" -c:v h264_vaapi -b:v 8M -maxrate 8M -bufsize 16M -f null - 2>&1 | grep -E "speed=|rror" | tail -2
rm -r $D
```

What each result means. "Near A" is: grey within 12, U and V within 8, on average.

| Result | What is built |
|---|---|
| B, second or third line, is near A in U and V | The chip changes the colours itself: HLG live in 1080p. The best and simplest |
| B's lines are all the same, one of C is near A | The chip with stronger colours, live in 1080p; the start-up test chooses how strong |
| Neither, but D is near A | The chip's HDR10 way with a changed contrast; the start-up test chooses the values |
| None of them, E says `ok` | The Vulkan filter, after one more measurement of its speed |
| None at all | Not live on this NAS: an SDR version is made ahead at night on the processor, where the speed does not matter. Until it is there the picture stays pale |
| F is 1.5 or more | It is fast enough for live. From 1.0 to 1.5: live in 720p. Below: only versions made ahead |

## 19. The library's list and the small pictures (2026-12-28)

On a Mac with a release build and made data; **nothing of this is measured on the NAS yet**.

**The list**, 10,000 films and 50,000 episodes, one page of 60, median, in ms. "Slow cores" are the Mac's efficiency cores at the lowest priority. The
plain loop (only arithmetic) took 21 to 22 ms on the fast ones, and 47.6 (old) and 37.9 (new) on the slow ones, so the two slow columns are not
quite from the same speed.

| Page | Old | New | Old, slow cores | New, slow cores |
|---|---|---|---|---|
| By name | 78.5 | 2.6 | 497 | 13.9 |
| By name, page 50 | 81.2 | 2.6 | 479 | 15.8 |
| By date added | 78.7 | 3.5 | 471 | 21.1 |
| By rating | 77.9 | 2.9 | 411 | 18.0 |
| Last played | 77.8 | 17.9 | 414 | 108.1 |
| One genre | 70.4 | 1.3 | 403 | 8.6 |
| One person | 51.7 | 0.1 | 285 | 0.4 |
| A word | 1.7 | 0.8 | 7 | 5.7 |
| Not watched | 81.4 | 16.7 | 348 | 86.7 |
| Begun | 79.4 | 15.3 | 232 | 84.8 |
| Letters | - | 2.1 | - | 11.0 |
| Genres, decades and the like | - | 4.6 | - | 34.4 |

**The pictures**, films of one hour, on the processor:

| Film | Pictures | Time | Kept | First sheet |
|---|---|---|---|---|
| 4K HDR HEVC, 22.8 GB | 360 | 21 s | 1.1 MB | 46 ms, 180 KB |
| 1080p H.264, 3.7 GB | 360 | 4.3 s | 1.8 MB | 51 ms, 512 KB |

ffmpeg took up to 430 MB of memory for the 4K film. With the NAS taken as seven times slower (an assumption), a 4K film of two hours takes about five
minutes and an episode of 45 minutes under half a minute; the disk of the NAS may add to that.

Again: `cargo test --release -p ar-server --lib how_long_a_large_library_takes -- --ignored --nocapture`, and
`cargo test --release -p ar-stream --test previews how_long_a_film_takes -- --ignored --nocapture`.

## 20. Reading a film to its end, and versions in pieces (2026-12-28)

On the development Mac; **nothing of this is measured on the NAS**.

**The time.** One hour of made 4K HEVC, 10 bits, 50 Mb/s (22.7 GB), picture and sound: **5.8 minutes** on the graphics chip, **9.4 minutes** on the
processor with all its cores. A small NAS has a slow processor and a chip made for this, so the distance should be larger there.
Again: `AR_FILMS=/a.mkv AR_CHIP=1 cargo test --release -p ar-stream --test versions how_long_reading -- --ignored --nocapture`.

**What is found.** A minute of made 1080p (noisy, open groups), damaged at one place, 20 tries for each; how often ffmpeg complained:

| Damage | HEVC, processor | HEVC, chip of the Mac | H.264, processor | H.264, chip of the Mac |
|---|---|---|---|---|
| 1 bit | 0 | 20 | 5 | 20 |
| 16 bytes | 2 | 20 | 6 | 20 |
| 4 KB of zeros | 1 | 20 | 14 | 20 |
| 64 KB of zeros | 15 | 20 | not measured | not measured |
| 700 KB of zeros | 20 | 20 | not measured | not measured |
| 64 KB left out | 20 | 20 | not measured | not measured |

- The Mac's chip finds everything the processor finds, and more. What only the chip says does not refuse a file, as the processor has the last word: small
  damage that the processor passes over is let through, as before.
- What the chips of Intel and AMD report under Linux is not measured. The structure of the file, missing parts and the length are read by ffmpeg itself
  in either case.

**A stop in the middle of a version.** 25 minutes of 4K, made into 1080p on the Mac's chip, the server told to stop twice, with 2 and with 4 pieces done:
it ended within 0.1 s, went on by itself with the third and the fifth piece, and the film had all its 36,000 pictures.
