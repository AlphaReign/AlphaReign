# The web player (inside the server's web app)

## Where it lives

In the existing React app (`web/`), same components, fonts, colour schemes and light/dark modes as
every other page. No second app. Route `/watch/:itemId` (with `?t=` for a start time), full window,
with the app's header hidden while playing.

## "Like Plex when you go to the server" **[Q4]**

Today the app opens on a home page built for running the server (requests, downloads, activity).
Recommended: a watch-first home for everyone (Continue watching, Next up, Recently added, one row per
library, posters), with the current pages kept one click away, and the admin's home unchanged unless
they choose it. The title and episode pages get a Play button (with Resume at a position) beside the
existing Plex and Jellyfin buttons; the episode rows get a Play button too.

## Playback

- **hls.js** (Apache-2.0) on Chrome, Edge and Firefox (Media Source Extensions); **native HLS** in
  Safari, which also plays HEVC and Dolby Vision in fMP4. A direct-play file goes straight into the
  `<video>` element.
- Capability profile built in the browser from `MediaSource.isTypeSupported` and
  `navigator.mediaCapabilities.decodingInfo` (including HDR), cached per browser.
- Audio tracks are HLS audio renditions: switched in hls.js without reloading video.
- Subtitles: WebVTT drawn by the page itself (styled like the app, size and background settings);
  ASS drawn in the page with a WebAssembly libass renderer; PGS drawn on a canvas. Burn-in only when
  none of these is possible **[Q5]**.
- Controls: play, pause, seek bar with chapters, ±10 s, volume, audio and subtitle menus, quality
  (Auto, Original, 1080p, 720p, 480p), full screen, picture-in-picture, AirPlay in Safari, Cast button
  once the receiver exists. Keyboard: space, arrows, F, M, C. Media Session API for the system's
  media keys and lock screen.
- Next episode: an "Up next" card near the end, play the next one automatically (setting).
- Resume: progress sent every 10 s and on pause, stop and leave (`api.md`).
- An info panel (one key) shows what the server is doing and why: direct play, remux or transcode,
  reasons, codecs, bitrate, buffer, dropped frames. Makes reports from testers precise.

## Browser limits that shape the design

- Six connections per server over plain HTTP/1.1. The event stream already shares one connection
  through a SharedWorker; playback adds one or two (video and audio segments). Fine for one player per
  browser; serving over HTTPS with HTTP/2 removes the limit **[Q1]**.
- Firefox has no HEVC; Chrome and Edge play HEVC only with hardware support. The profile check finds
  this; the server transcodes to H.264 for them.
- Autoplay with sound needs a click first; Play is that click.

## Size

hls.js adds about 150 KB compressed, the ASS renderer about 1 MB (loaded only when an ASS track is
chosen). The player page is loaded only when someone presses Play, so the rest of the app stays as fast
as now.
