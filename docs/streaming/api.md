# Session and segment API (first draft of the client contract)

Status: draft 0. Every client (web player, Apple, Android, Windows, Roku, TV web apps, Cast receiver)
will follow this. Fields are added, never renamed or removed, once version 1 is frozen (phase 6 in
`README.md`). Errors keep today's shape: `{"error": {"code": "...", "message": "..."}}`.

## Two kinds of URL

- **Control** under `/api/v1/play/...`: signed-in requests, the same session cookie or `X-Api-Key` as
  the rest of the API. Native clients will need a token of their own for sign-in **[Q1]**; that part of
  the contract is written once remote access is decided.
- **Media** under `/stream/{token}/...`: playlists, segments, subtitles and the original file. The token
  is random (128 bits), belongs to one playback session and one user, and stops working when the session
  ends or the user is disabled. It sits in the path because AVPlayer, Roku, Cast receivers and TV
  players cannot be relied on to send cookies or headers with every segment. Media responses are never
  gzip-compressed (today every response is) and never logged as slow.

## Control

### Start: `POST /api/v1/play/sessions`

```json
{
  "item_id": 123,
  "media_file_id": 456,
  "audio_track": 1,
  "subtitle_track": 3,
  "start": 1312.5,
  "quality": "auto",
  "profile": { "...": "capability profile, see playback.md" }
}
```

`media_file_id`, `audio_track`, `subtitle_track` and `start` are optional: the server picks the best
file, the user's preferred languages, and the resume position.

Answer:

```json
{
  "session_id": "s_8f2c...",
  "method": "remux",
  "reasons": ["container_not_supported", "audio_codec_not_supported"],
  "video":    { "action": "copy",    "codec": "hevc", "width": 3840, "height": 2160, "hdr": "hdr10" },
  "audio":    { "action": "convert", "from": "dts", "codec": "eac3", "channels": 6, "track": 1 },
  "subtitle": { "action": "client",  "format": "pgs", "track": 3 },
  "duration": 7421.3,
  "start": 1312.5,
  "urls": {
    "hls": "/stream/t_6b1e.../master.m3u8",
    "file": null,
    "subtitle": "/stream/t_6b1e.../s/3.sup"
  },
  "tracks": {
    "audio":     [{ "index": 1, "language": "en", "title": "DTS-HD MA 5.1", "codec": "dts", "channels": 6, "default": true }],
    "subtitles": [{ "index": 3, "language": "en", "title": "English", "format": "pgs", "forced": false }]
  },
  "next": { "item_id": 124, "title": "S01E05" }
}
```

`method` is `direct`, `remux` or `transcode`. For `direct`, `urls.file` is set and `urls.hls` is null.
`reasons` use fixed codes so each client can show them in its own words.

### Change: `PATCH /api/v1/play/sessions/{id}`

Body: any of `audio_track`, `subtitle_track`, `quality`. Answer: the same shape as Start. Changing the
audio track or a text subtitle does not restart the video; only a change that needs a different
picture (quality, burned-in subtitle on or off) does, and then the player reloads the playlist at its
current position.

### Report: `POST /api/v1/play/sessions/{id}/progress`

Every 10 s while playing, and at pause, seek, stop and leaving the page:

```json
{ "position": 1350.2, "state": "playing", "buffered_to": 1392.0, "stalls": 0, "stall_ms": 0 }
```

Stores the resume position, keeps the session alive (a session with no report for 60 s is ended),
lets the server throttle against the real play position, and feeds the stall numbers used to judge
smoothness. Marks the item watched near the end (`playback.md`).

### End: `DELETE /api/v1/play/sessions/{id}`

Stops the work and frees the media token after a short grace period (30 s), so a reload of the page
can pick up the same session.

### Now playing: `GET /api/v1/play/sessions`

Admin: every session, with user, title, method, reasons, position, bandwidth, and the server's load.
A user: their own sessions. The same data goes out on the event stream as `playback` events.

## Media

| URL | What |
|---|---|
| `/stream/{t}/file` | Original file, byte ranges (direct play) |
| `/stream/{t}/master.m3u8` | Master playlist: one video variant, audio and subtitle renditions |
| `/stream/{t}/v/{q}/index.m3u8` | Video playlist for quality `q` |
| `/stream/{t}/v/{q}/init.mp4`, `/stream/{t}/v/{q}/{n}.m4s` | Video init segment and segment `n` |
| `/stream/{t}/a/{track}/index.m3u8`, `.../init.mp4`, `.../{n}.m4s` | Audio rendition |
| `/stream/{t}/s/{track}/index.m3u8`, `.../{n}.vtt` | WebVTT rendition for HLS players |
| `/stream/{t}/s/{track}.vtt`, `.ass`, `.sup` | Whole subtitle file for clients that draw it themselves |
| `/stream/{t}/trickplay/{n}.jpg` | Seek preview tiles (later phase) |

Playlists are complete VOD playlists from the first request (`#EXT-X-PLAYLIST-TYPE:VOD`,
`#EXT-X-ENDLIST`), so every player can seek anywhere at once:

- **Transcode:** segments on a fixed grid of the timeline (first draft: a 1 s first segment, then 3 s),
  with keyframes forced on the grid. Segment `n` always covers the same seconds, whichever ffmpeg run
  made it. Grid lengths will be tuned with the measuring harness.
- **Remux:** segments follow the source's real keyframes, from the keyframe index (grouped to at least
  3 s, at most the source's own keyframe distance).
- Audio is its own rendition, on the same grid as the video, so switching tracks never touches the
  video job.

Asking for segment `n`:

- Made already: answered at once from the session's cache.
- The running job will reach it soon (within about 2 segments): the request waits, woken by the job
  the moment the segment is finished (no file-system polling), up to 15 s.
- Anything else is a seek: a job starts at `n`'s start time, and the old job stops once nothing waits
  on it. Segments already made stay in the cache, so seeking back is instant.
- Server full: `503` with `Retry-After` and an `error.code` of `capacity_full`; the control API offers a
  lower quality or a remux instead before it ever comes to this.

## Versioning

Every control answer carries `"contract": 1`. A client checks it and tells the user to update when the
server is newer than it understands.
