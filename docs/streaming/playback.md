# Playback decision

Marks like **[Q3]** point to a question in `questions.md`; that point changes with the answer.

## Three ways to play, cheapest first

1. **Direct play.** The client receives the original file over HTTP with byte ranges. No ffmpeg runs.
   Used when the client can play the container, every chosen stream and the chosen subtitle, and the
   file's bitrate fits the client's limit.
2. **Remux.** Video is copied. The container becomes HLS with fMP4 segments. Audio is copied when the
   client can play it, otherwise converted (DTS or TrueHD to E-AC-3, AC-3 or AAC). Costs under one core
   and starts in about 50 to 160 ms (`measurements.md`). Used when only the container or the audio is
   the problem, which is the usual case for MKV in a browser.
3. **Transcode.** Video is decoded and encoded again. Used when the client cannot decode the video
   codec, profile, bit depth or HDR format, when the bitrate must be lowered, or when an image subtitle
   has to be burned in because the client cannot draw it.

Each stream is decided on its own: a film can have video copied, audio converted and subtitles sent
as WebVTT, all in one session. Jellyfin and Plex both fall back to a full transcode in cases where only
one stream needed work (an audio track or a subtitle); we never do.

## Who decides: the server

The client describes what it can play. The server knows the file and decides, and returns the decision
with its reasons, so every client gets the same rules and the same explanation ("Transcoding: the
browser cannot play DTS audio" is shown in the player's info panel).

## What a client sends: the capability profile

Sent when a session starts (see `api.md`). Small, flat, and derived from what the platform reports
(the browser asks `MediaSource.isTypeSupported` and `navigator.mediaCapabilities.decodingInfo`; Apple
asks AVFoundation; Android asks MediaCodecList). No hand-written device tables on the server.

```json
{
  "client": { "kind": "web", "name": "Safari 20 on macOS", "version": "0.2.0" },
  "containers": ["mp4", "webm", "hls-fmp4"],
  "video": [
    { "codec": "h264", "profiles": ["high"], "max_level": "5.1", "max_width": 3840, "max_height": 2160, "bit_depth": [8] },
    { "codec": "hevc", "profiles": ["main", "main10"], "bit_depth": [8, 10], "hdr": ["hdr10", "hlg", "dovi-8.1"] },
    { "codec": "av1", "bit_depth": [8, 10], "hdr": ["hdr10"] }
  ],
  "audio": [
    { "codec": "aac", "max_channels": 8 },
    { "codec": "eac3", "max_channels": 8 },
    { "codec": "ac3", "max_channels": 6 },
    { "codec": "opus", "max_channels": 2 }
  ],
  "subtitles": { "text": ["webvtt"], "styled": ["ass"], "image": ["pgs"] },
  "display": { "width": 3840, "height": 2160, "hdr": true },
  "max_bitrate": 120000000,
  "network": "lan"
}
```

- `subtitles.styled` and `subtitles.image` list what the client can draw itself. The web player can
  draw ASS and PGS in the page **[Q5]**; a client that cannot is sent WebVTT or a burned-in picture.
- `network` is `lan` or `remote`, worked out by the server from the address and confirmed by the
  client's own bandwidth estimate **[Q1]**.
- `max_bitrate` comes from the user's choice in the player (Auto, Original, 20, 8, 4, 2 Mb/s) and from
  limits the admin sets per user or for remote play **[Q8]**.

## The order of tests

For the chosen video, audio and subtitle tracks:

1. Video codec, profile, level, bit depth, size and HDR format in the profile, and bitrate under the
   limit: video can be copied. Otherwise transcode video, to the best codec the client lists (HEVC when
   offered and the encoder exists, else H.264), at the size and bitrate the limit allows.
2. HDR source and client without HDR: transcode with tone mapping. Dolby Vision profile 5 without
   client support: transcode. Dolby Vision 7 or 8 with an HDR10 base layer: copy the base layer.
3. Audio codec and channels in the profile: copy. Otherwise convert to the best listed codec,
   keeping 5.1 when the client allows it.
4. Subtitle: text format the client draws: send it beside the video. Text it cannot draw: convert
   to WebVTT. Image it cannot draw: burn in (forces a video transcode, the one case where a
   subtitle costs the whole picture).
5. If video, audio and container all pass: direct play. If video passes and anything else fails:
   remux. Otherwise transcode.

## What the server must know about each file

Today only the first video and audio stream are stored, and only for imported files. Streaming needs,
for every file and every stream: codec, profile, level, size, bit depth, frame rate, colour primaries,
transfer, matrix, HDR and Dolby Vision data, bitrate, language, title, default and forced flags,
channels and layout, and subtitle format. Plus a keyframe index (times of all keyframes), needed to
build exact remux playlists. Both are read in the background after a scan or import, so pressing
Play never waits for ffprobe. A file not read yet is read at Play (18 to 60 ms measured).

## Resume and watched

Watch state today is "played or not", with no position. Streaming adds a position per user and item,
saved by the player every 10 seconds and at pause, stop and leave. Near the end (default 90 percent,
or the start of the credits once known) the item is marked watched through the same path as a watch
reported by Plex or Jellyfin, so the delete-after-watching rule applies the same way **[Q6]**.
