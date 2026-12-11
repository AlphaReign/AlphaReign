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

## Still to measure

- The same tests on the NAS (only with the owner's permission), and in Docker on this Mac with a CPU limit.
- Real films: grain, film cuts, long GOPs, Dolby Vision, PGS subtitles.
- Click to first picture in a browser, not only first segment on disk.
- Jellyfin on the same machine and sources, same tests (see `smoother.md`).
