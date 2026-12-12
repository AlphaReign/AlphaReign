# Faster, better, smoother than Jellyfin: what that means and how it is measured

Read from Jellyfin's server and web source (GPL-2.0; read for behaviour only, no code copied) and
from Emby and Plex documentation and forums. Links are to public issues and threads.

## Where they lose time or break, and what we do instead

| Their behaviour | Effect users report | Ours |
|---|---|---|
| Jellyfin serves a segment only when the next one exists, found by polling the folder every 100 ms, and waits for 2 segments before the first byte (3 s segments when transcoding, 6 s when copying) | Slow start; minutes on network storage ([#11050](https://github.com/jellyfin/jellyfin/issues/11050)) | A segment is served the moment it is closed, signalled in-process; first segment 1 s. Measured 260 ms to the first segment on the Mac |
| Remux playlists built from keyframes counted from 0 (MKV only; other files get equal lengths), but ffmpeg restarted with `-ss` cuts relative to its new start | Seek stalls, endless buffering, 0.5 s gaps ([#18383](https://github.com/jellyfin/jellyfin/issues/18383), [#16070](https://github.com/jellyfin/jellyfin/issues/16070), [#18376](https://github.com/jellyfin/jellyfin/issues/18376)); same freeze in Emby on LG | Keyframe index for every file in the background; transcodes on a fixed grid with forced keyframes; seeks start on the grid with timestamps kept on the source timeline. Later: Rust remux that cuts each segment straight from the index |
| Any seek more than about 24 s ahead kills ffmpeg | Restarts; with throttling on, restart loops every 30 s after half an hour ([#18879](https://github.com/jellyfin/jellyfin/issues/18879)) | Restart is cheap (measured 50 ms remux, 600 ms transcode), but the cache keeps what was made, a near seek waits on the running job, and seeking back never restarts |
| One audio track muxed into the video; a switch is a new session and a new ffmpeg | Slow switch, sometimes a full transcode ([#15988](https://github.com/jellyfin/jellyfin/issues/15988)) | Audio as separate HLS renditions: switch without touching video |
| PGS and VobSub burned in on most clients; ASS burned in unless a setting is on | A free remux becomes a 4K decode and encode; 0.7x on Plex, stutter on Jellyfin | Draw ASS and PGS in the client; burn-in only as a last resort |
| Throttling and segment cleaning off by default (forced off by a 2025 Jellyfin migration), timer-based, racy | Disk fills with fast remuxes ([#16608](https://github.com/jellyfin/jellyfin/issues/16608)) | Always on, driven by the play position, remuxes included |
| No admission control or queue; hardware chosen by hand; hardware decode of HEVC off by default; no software retry when hardware fails | Two transcodes freeze a 4-core NAS; HDR fails on J4125-class machines | Measured budget, admission at a cheaper plan instead of stalling, hardware tested at start-up, software fallback per job |
| Hardware transcoding and tone mapping are paid features in Plex and Emby | | Free, as in Jellyfin |

## The numbers that decide it

All measured by an automated harness: a headless browser plays through hls.js and the native player,
records player events, and the server records its own timings per session. The same files and the same
actions are run against Jellyfin (in Docker on the same machine, same files) so every number has a
baseline.

| Measure | How | Target to call it better (first proposal) |
|---|---|---|
| Click to first picture, direct play / remux / transcode | Play click to the first `playing` event | Under 0.5 s / 0.8 s / 1.2 s on the Mac; NAS targets set after the first NAS run; and at least 2x faster than Jellyfin on each |
| Seek to picture, inside the buffer / outside / far | Seek to `playing` | 0.1 s / 0.6 s remux, 1.0 s transcode |
| Stalls per hour of playback at 1x | `waiting` events after start | 0 on the LAN, with 4 simultaneous streams on the NAS |
| Seek gaps | Buffered ranges and decode errors after 100 random seeks | 0 gaps, 0 errors (Jellyfin baseline measured) |
| Audio track switch | Switch to new sound heard | Under 1 s, video never stops |
| Subtitle on | Switch to first line shown | Under 0.5 s, never a transcode for text, ASS or PGS in the web player |
| Streams before anyone stalls | Add 1080p transcodes until one stalls | Equal to the measured budget; Jellyfin baseline on the same machine |
| CPU per stream | Server spans and process stats | Remux under 2% of one core at 1x |
| Disk used by the cache | Peak per session | Within the cap, always |
| Remux share | Share of plays that are direct or remux | Reported per client type; higher is better |

"Smoother than Jellyfin" is reached when every line is at or past its target and better than the
Jellyfin baseline, on the Mac and on the reference NAS.

## First results (2026-12-11, `measurements.md` section 9)

Remux on the Mac: first picture 253 to 278 ms against Jellyfin's 341 to 343 ms; seeks 15 ms against
12 ms when both have the place made, 84 ms against 58 ms when we restart and Jellyfin has the whole film
made already; 158 MB written against 927 MB after 4 s of a 20-minute film; no stalls on either. Not
yet "smoother than Jellyfin" by the table above: transcodes and the NAS are where Jellyfin's
complaints are, and both are still to be measured.

## Third run (2026-12-11, `measurements.md` section 10)

Like for like in Docker: transcode start 559 ms against Jellyfin's 1067 ms; remux start 239 ms
against 316 ms; transcode seek median 586 ms against 49 ms (Jellyfin had encoded ahead), worst
1026 ms against 3329 ms; no stalls on either. Faster to start everything; behind on seeks into a
transcode that Jellyfin has already made. That is the next thing to close.

## Fourth run (2026-12-11, `measurements.md` section 11)

- Better than Jellyfin: starting anything (transcode 0.4-0.6 s against 0.95-1.0 s; 4K 0.8-1.2 s
  against 2.5 s), seeking in a long film being converted (median about 0.5 s against 0.9 s), the
  worst seek, disk use, and many viewers of the same file (made once).
- Not yet: the median seek on a short file Jellyfin has already converted ahead (about 0.3-0.4 s
  against 0.04 s), and many different conversions at once (Jellyfin holds 8 × 1080p HDR and 5 × 4K
  on this Mac without a stall, AlphaReign 4 and none). Those are the next things to close.

## Fifth run (2026-12-11, `measurements.md` section 12)

- Now level with Jellyfin on many different conversions at once (8 × 1080p HDR and 5 to 7 × 4K on
  this Mac without a stall, as Jellyfin), with the first picture under load in a third of the time.
  The causes were x264 settings, a 4K picture larger than a browser at 8 Mb/s needs, and opening
  segments that needed three times real time, not racing ahead (measured and rejected).
- Now level on the short-file seek median (about 40 ms against 36 ms), still ahead on the first seek
  beyond what is made, on the long film (about 330 ms against 890 ms) and on every first picture.
- New: a viewer over the budget gets a lower quality or a clear "busy, try again"; Jellyfin takes
  everyone and all of them stall.
