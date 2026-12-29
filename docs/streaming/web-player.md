# The web player, and the web app as a bundle of its own

## Where it lives

In the server's React app (`web/`): same components, fonts, colour schemes, light and dark. Route
`/watch/:itemId` (with `?t=` for a start time), full window, the app's header hidden while playing.
The player code is loaded only when someone presses Play.

## The watch-first home (decided)

Everyone lands on a home built for watching: Continue watching (from `/api/v1/play/continue`), Next
up, Recently added, one row per library, posters. Today's pages stay one click away. An admin chooses
their own home (watch-first or today's) in the account settings. Title and episode pages get Play
(and Resume at a position) beside the Plex and Jellyfin buttons.

## Playback

- **hls.js** (Apache-2.0, added to `web/package.json`) in Chrome, Edge and Firefox; Safari's own HLS,
  which also plays HEVC and Dolby Vision in fMP4. A direct-play file goes straight into `<video>`.
- The capability profile comes from the browser: `MediaSource.isTypeSupported` and
  `navigator.mediaCapabilities.decodingInfo` (HDR included), cached per browser.
- Audio tracks are HLS renditions: switched in hls.js without reloading the video.
- Subtitles (built): WebVTT from the stream; ASS drawn by JASSUB (libass in WebAssembly, LGPL,
  about 900 kB compressed, loaded only for an ASS track); PGS drawn by libpgs (MIT). The profile says
  so, so the server never burns a subtitle into the picture for the web player.
- Controls: play, pause, seek bar with chapters, ±10 s, volume, audio and subtitle menus, quality
  (Auto, Original, 1080p, 720p, 480p), full screen, picture-in-picture, AirPlay in Safari. Keyboard:
  space, arrows, F, M, C. The Media Session API for media keys and the lock screen.
- Up next while the credits run, else in the last 30 s; the next one plays by itself at the end.
- Skipping (built): `web/src/lib/skipping.ts` decides, once a look, whether to jump, to offer a button or to show Up next.
- When playing fails (built): `web/src/lib/going-on.ts` says what counts as failed, how long to wait and when to stop. The last picture stays
  until the next way plays.
- Progress every 10 s and on pause, stop and leaving (`api.md`).
- An info panel shows direct play, remux or transcode, the reasons, codecs, bitrate, buffer and
  dropped frames, so testers' reports are precise.

## The web part on its own (decided: "slice the web portion out and bundle it on its own")

The same code builds two ways:

1. **Inside the server** (today): served by the server at `/`, talks to `/api/v1` on the same origin
   with the session cookie.
2. **On its own**: a static bundle (a folder of files, or a TV package later) that asks for a server
   address at first start and talks to it across origins with a device token.

What that needs from the start, so nothing is rewritten later:

- One place that knows the server: `web/src/lib/api.ts` takes its base address from a small
  `server` module (same origin when inside; the saved address when on its own) instead of the fixed
  `/api/v1` it uses now. Media URLs from the API are relative and get the same base.
- One place that knows how to sign in: cookie inside, `Authorization: Bearer` token on its own.
- The server answers cross-origin requests only for origins the admin allows (a setting), and only
  with tokens, never cookies.
- Pages never read `window.location` to find the server.
- The build has a target for each: `vite build` (inside, as now) and `vite build --mode standalone`
  (on its own, with a first-start "Which server?" page).
- The TV packages (Samsung, LG) and the Cast receiver later reuse the standalone build with a
  remote-control focus layer; see `clients.md`.

## Browser limits that shape the design

- Six connections per server over plain HTTP/1.1. The event stream already shares one connection
  through a SharedWorker; playback adds one or two. Through the owner's reverse proxy with HTTPS,
  HTTP/2 removes the limit.
- Firefox has no HEVC; Chrome and Edge play HEVC only with hardware support. The profile finds this;
  the server converts to H.264 for them (phase 3).
- Autoplay with sound needs a click first; Play is that click.
