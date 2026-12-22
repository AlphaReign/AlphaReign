# Playback decision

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
  "containers": ["mp4", "webm"],
  "video": [
    { "codec": "h264", "maxWidth": 3840, "maxHeight": 2160 },
    { "codec": "hevc", "bitDepth": [8, 10], "hdr": ["hdr10", "hlg", "dovi"] },
    { "codec": "av1", "bitDepth": [8, 10], "hdr": ["hdr10"] }
  ],
  "audio": [
    { "codec": "aac", "maxChannels": 8 },
    { "codec": "eac3", "maxChannels": 8 },
    { "codec": "ac3", "maxChannels": 6 },
    { "codec": "opus", "maxChannels": 2 }
  ],
  "subtitles": { "text": ["webvtt"], "styled": ["ass"], "image": ["pgs"] },
  "maxBitrate": 120000000
}
```

- `subtitles.styled` and `subtitles.image` list what the client can draw itself. The web player can
  draw ASS and PGS in the page; a client that cannot is sent WebVTT or a burned-in picture.
- Whether a client is at home or outside is worked out by the server from its address. Outside the
  home is through the owner's own reverse proxy or VPN.
- `maxBitrate` comes from the user's choice in the player (Auto, Original, 20, 8, 4, 2 Mb/s) and from
  limits the admin sets: original quality at home, at most 8 Mb/s outside by default, changeable per user (also to no limit).

## The order of tests

For the chosen video, audio and subtitle tracks:

1. Video codec, profile, level, bit depth, size and HDR format in the profile, and bitrate under the
   limit: video can be copied. Otherwise transcode video, to the best codec the client lists (HEVC when
   offered and the encoder exists, else H.264), at the size and bitrate the limit allows.
2. HDR source and client without HDR: transcode with tone mapping. Dolby Vision profile 5 without
   client support: transcode. Dolby Vision 7 or 8 with a base layer the client shows (HDR10, HLG for 8.4,
   SDR for 8.2): copy the base layer.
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
reported by Plex or Jellyfin, so the delete-after-watching rule applies the same way. Positions are not synced with Plex or Jellyfin; watched marks are sent to them in a later version.
