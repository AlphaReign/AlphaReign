# Session and segment API: contract draft 1

Status: version 1, **not frozen yet**. 0.2.0 ships with it; it is frozen once the Apple app has
used it (the owner's decision, 2026-12-12), so what that app finds can still change it. The parts
marked **built** run on the server and are measured. Every client follows this. Once frozen, fields
are only added, never renamed or removed.

Errors keep the server's shape: `{"error": {"code": "...", "message": "..."}}`. Every control answer
that starts or changes a session carries `"contract": 1`; a client that finds a higher number tells
the person to update the app.

## Sign-in

- The web app uses the session cookie, as the rest of the app does. **Built.**
- Scripts and tests use the `X-Api-Key` header. **Built.**
- Native apps: a device token, sent as `Authorization: Bearer <token>`. One token per device, listed
  and signed out on the account page (My settings, Devices); only its SHA-256 is stored. **Built.**
  - `POST /api/v1/auth/devices` with `{"username", "password", "name"}` (name: "Living room Apple
    TV"): 201 `{"token", "deviceId", "user"}`; 401 `bad_credentials`; the same limits on guessing as
    the web sign-in.
  - By a code, for a TV: `POST /api/v1/auth/devices/code` with `{"name"}` (no sign-in): 201
    `{"code": "ABCD-2345", "pollToken", "expiresIn": 600, "interval": 3}`. The TV shows the code;
    the person types it on My settings, Devices, or scans a QR code of
    `<server>/account?device=ABCD-2345`, which fills it in and still asks them to press the button (`POST /api/v1/auth/devices/code/confirm` with
    `{"code"}`, signed in). The TV asks every `interval` seconds with
    `POST /api/v1/auth/devices/code/poll` and `{"pollToken"}`: 202 `{"waiting": true}`, then once 200
    `{"token", "deviceId", "user"}`, or 404 when the code expired.
  - `GET /api/v1/auth/devices`: the person's devices (an admin sees all), `current` true for the one that asks (from 0.2.0-pre.24 on);
    `DELETE /api/v1/auth/devices/{id}`: sign one out; its token stops at once, and so do what plays on
    it and its event stream.
  - A token stops working when its user is disabled. A 401 means: sign in again.
- **Is this the server I signed in to?** **Built.** `GET /api/v1/setup` (no sign-in) has `serverId`:
  random, made once, kept in the database. Both sign-in answers above also have `serverId` and
  `serverKey`, a secret of this device and this server: keep it with the token (in the keychain).
  Before a device sends its token to an address or on a network it has not used, it asks
  `GET /api/v1/setup?deviceId=<id>&challenge=<16 to 200 random characters>` and compares `proof` with
  `HMAC-SHA256(serverKey, challenge)`: the key is the text of `serverKey` as it is (not decoded from
  hex), the answer is lower-case hex. Use a new challenge each time. No match or no `proof`: do not
  send the token. A device from before this asks once, at its known address, `GET
  /api/v1/auth/devices/key` with its token: `{"deviceId", "serverId", "serverKey"}`.
  - What it does not do: over plain http, someone in the middle who can reach the real server can pass
    the question on. Only https stops that.
  - A copy of the database (a restored backup) is the same server, with the same id.

- **Finding the server** at home: Bonjour, type `_alphareign._tcp`, the name is the instance name, the
  port is the server's; TXT `id` (the `serverId` above), `version`, `https` (`0`: what is announced is
  the server itself, not a proxy before it) and `path` (empty). **Built.** Off with the setting
  `network.announce`; from Docker it gets out only with the host's network, so an app keeps its field
  for an address. Anybody can announce any id: the proof above decides, not the announcement.

Remote use is through the owner's own reverse proxy or VPN; there is no relay service.

## Control: `/api/v1/play/...`

### Start: `POST /api/v1/play/sessions` **built**

```json
{
  "itemId": 123,
  "mediaFileId": 456,
  "audioTrack": 1,
  "subtitleTrack": 3,
  "start": 1312.5,
  "quality": "auto",
  "profile": {
    "containers": ["mp4"],
    "video": [{ "codec": "h264" }, { "codec": "hevc", "bitDepth": [8, 10], "hdr": ["hdr10", "hlg"], "maxWidth": 3840, "maxHeight": 2160 }],
    "audio": [{ "codec": "aac", "maxChannels": 6 }, { "codec": "eac3", "maxChannels": 8, "atmos": true }],
    "subtitles": { "text": ["webvtt"], "styled": ["ass"], "image": ["pgs"] },
    "maxBitrate": 0
  }
}
```

`mediaFileId`, `audioTrack`, `subtitleTrack`, `start` and `quality` are optional; `remembered` too, see "Subtitles and sound that hold for the whole show". Without `start` the
server uses the person's resume position. Without `audioTrack` it picks an Atmos track the client plays
as Atmos (`"atmos": true` on that codec), else the file's default. When a file rule replaced the file, only tracks in the
language the file before began with count, if there are any: play the track in `audio.index`, not the one marked `default`. `quality` is `auto` (the best the
limits allow), `original`, or a height: `2160p`, `1440p`, `1080p`, `720p`, `480p`. Outside the home the server applies the
user's own limit, else the setting (8 Mb/s by default). Track numbers are the file's stream indexes, as listed in
`tracks`.

`subtitles.embedded`, optional (from 0.2.0-pre.24 on, with `embedded_subtitles` in `capabilities`): the plain text formats the client reads **out of the original file** and draws itself, as the tracks name them in `codec`: `subrip`,
`mov_text`, `webvtt`, `text`. A track of these, chosen by the person or by `remembered`, then never changes the method: when picture, sound and container can play as they are, the answer is `direct`, and `subtitle` is `{"action": "client", "index", "codec": "subrip"}`
with the format in the file. `urls.subtitle` still has it as WebVTT, for a client that would rather load it. When the file is repackaged or converted for another reason, the track is not in what is sent, and comes as WebVTT as always (`convert`). So name `webvtt` in `text` as well. Left out, nothing changes.

`versionId`, optional: which file of the film is played. A film can have **versions**: files the server
made from the original and keeps beside it (file-rules.md). **Built.**

- Left out: the server chooses. A client that knows nothing of versions gets the right file by itself.
  It takes a file that needs no conversion before one that does, then the most lines the screen shows,
  then HDR, then sound that is not converted. When every file must be converted, the one that costs the
  server least.
- `0`: the original. Another number: that version, from `versions` of an earlier answer or of
  `GET /api/v1/play/items/{id}/versions` (`{"versions": [...]}`, for a list before playing; the user must
  be allowed to see the title). A version that is gone meanwhile: the server chooses.
- `mediaFileId` stays the original's number in every answer.
- Track numbers: send those of the last answer. When the server goes from the original to a version or
  back, it translates the numbers this device was given last for the film.
- A version that a device could not open or decode is not chosen by the server for that device any more; after
  two devices that play the same formats, not for any device of that kind; after devices of different kinds, for none. It stays in
  `versions`, and a person may still choose it.
- A subtitle that must be drawn into the picture is only in the original, so choosing one gives the
  original.

`previous`, optional: this start takes the place of a session that did not play. **Built.**

```json
"previous": { "sessionId": "8f2c...", "failed": "decode", "detail": "the player's own words" }
```

- `failed`: `open` (it never began), `decode`, `stalled` (it stops again and again) or `network`; and `larger`, which is no failure
  (see "A larger picture again").
- The server ends that session and picks what to do: after `open` or `decode` the next way for the
  same file (as it is, repackaged, converted, converted to H.264 on the processor), then the item's
  other files, versions among them; after `stalled` see "When it stalls"; after `network` the same way again. The answer has
  the reason `previous_failed` when it did not play and the way changed, and `stalled` after a stall.
- Always name the last session, not the first: the server remembers what failed before it (for some
  hours; after a restart of the server it begins again).
- 409 `no_way_left`: everything was tried. Show the error. After `network` the server never says so:
  a client counts those itself.
- Send `start` with the position to go on from.

**Going on by itself when playing fails: built (0.2.0-pre.14).** With `play_retry` in `capabilities` the server
knows every way, and the client has no ladder of its own. Without it, a client keeps what it does today.

- When playing fails, the client asks at once for the next way: the same start with the same `profile` and the same choices, `start`
  where the viewer is, and `previous`. It keeps the last picture and shows that it is loading; it asks the person nothing. It need not end the
  old session. Every failure is told so, also the first, and never by sending a smaller `profile`.
- What to send as `failed`: `open` when no picture came, or not within 45 s after the answer to the start, and nothing arrived in the last 10 s of
  them or what arrived shows nothing; `stalled` when after 45 s without a picture the first piece is still arriving (the line is slow: the server
  then takes a smaller picture, and does not remember that the device could not play this); `decode` when the player gave up
  later, or a piece was answered 500; `stalled` at once when a piece was answered 409 `too_slow`; `network` when the server cannot be reached.
- **When the picture stands still while it plays,** a client need not wait 45 s. That time is for the start and for after a jump, where nothing has played yet.
  The Apple app, from build 16 on:

  | The picture stands | After | First | Again |
  |---|---|---|---|
  | With enough of the film loaded: the player froze | 9 s | `network`, with the `detail` "the picture stood still, with enough of the movie loaded": the same way comes again, in the same size | In the same play: `decode` |
  | With nothing coming | 9 s; 20 s while the server converts and sends nothing | `network` | Without a minute of playing between: `stalled` |
  | Three times within a minute | At the third | `network` | The same: `stalled` |

  The web app waits 45 s for one that stands, and sends `stalled` then and at the third within a minute.
  A piece answered 500 or 409 will not come right by asking again: go on at once, without the player's own retries.
- **A device with two players** may send the profile of the other one with `previous`, after one failed: when that takes the file as it is and it was
  only given repackaged, the file as it is comes next (0.2.0-pre.16). So a client need not start anew without `previous`.
- The server gives each way at most once for one play: the file as it is, repackaged, a finished version, another file of the item, converted,
  converted on the processor. After `stalled` the same way may come a second time, and each smaller size follows. Then it answers 409 `no_way_left`.
- **The end:** on 409 `no_way_left`, or any other error of a start, the client stops and shows the `message` as it is: one sentence for the
  person, such as "This movie does not play on this device. The server tried 4 ways.", or after
  `stalled` "The connection is too slow for this movie, also with a small picture. The server tried 4 ways." or "This movie keeps
  stopping, also with a small picture. The server tried 6 ways." It offers "Try again", which is a new start without
  `previous`. After `network` the client tries after 1, 3 and 10 seconds; when it did not play for 30 s in between, it shows its own
  sentence. As a guard, no client starts more than 12 times for one play without 60 s of playing in between.
- `retry` in the answer: `{"attempt": 2, "message": "The file did not play as it is, so the server converts it."}`, or null for a first
  start. A player may show the message for some seconds; it does not have to.
- `appVersion`, optional in every start: the client's own version and build, such as `"0.2.0 (14)"`, at most 40 characters. The web app and
  other pages leave it out: the server knows the browser's version.
- **What a device could not play is remembered** for this device and this file: when a way failed with `open` or `decode` and a later one of the
  same play then played for a minute. The next start begins with the way that played, and has the reason `failed_before`. It is forgotten when
  the file, `appVersion` or the server's version changes. A person who chooses `"quality": "original"` or a `versionId` gets what they
  chose, and it is forgotten when that plays for a minute; so send those two only when the person chose them.
- After `stalled` and `network` nothing is remembered: that was the line or the moment. The next start without `previous` begins at the top.
- The admin's log has one line for each failure, `play failed`: who, what, which device and `appVersion`, what failed in which way with the
  `detail`, and what was taken instead. So a client that sends `previous` need not send the report `"state": "failed"` as well.

**When it stalls: built (0.2.0-pre.19).** The server measures each session while it sends, and looks at what the limit was before it makes the
picture smaller. Nothing changes in what a client sends.

- **The line** carried less than 1.2 times what the picture and sound need: the best picture that fits what it carried. That can be the full
  size with fewer bits. Reasons `stalled` and `line_slow`.
- **The server's own conversion** was too slow: a smaller one. Reasons `stalled` and `server_slow`.
- **Neither**, also when the disk, repackaging or the sound was slow, or nothing was measured: first the same way again from the same place, then the file
  converted in its full size, and smaller only when that stalls as well. Each of these twice. Reason `stalled`.
- So an answer after `stalled` may have the same `method` as before. That is right: play it.
- **Chosen by hand** (`quality` other than `auto`, or a `versionId`; the original too): the same three times in all. Then the server chooses for the
  rest of this play, by the rules above: the whole file first when the line has shown room, and smaller when the line or the
  conversion was the limit, or nothing tells. `retry.message` says so once: "1080p kept stopping, so AlphaReign chooses the quality for now." The client goes on
  sending the same choice; the server knows. Another choice, or a start without `previous`, counts anew. A limit from the settings
  (`maxBitrate`, or the person's own) is no such choice and always stays.
- After five minutes of playing, earlier stalls do not count any more for these steps.

**A larger picture again: built (0.2.0-pre.19), new for clients.** With `play_larger` in `capabilities`. A client that does nothing here stays with the
smaller picture until its next start without `previous`.

- The answer to a progress report may have `"larger": {"height": 2160}`: the picture was made smaller after a stall, and a larger one fits now.
  `height` is 0 when it is not known.
- To take it: a start as after a failure, with `previous` and `"failed": "larger"`, the same choices, and `start` where the viewer is. Keep the last
  picture meanwhile. From 0.2.0-pre.24 on the old session goes on giving what it has until the new one has sent a whole piece of its picture or reports that it plays, 60 seconds at most, and then ends by itself: a client can play on from it until then. It makes nothing new, so it costs no room. When the start fails, it stays as it was. It may be done at once, or at a better moment such as a pause; the offer comes with every report while it holds. Not taking it is
  fine. The answer has the reason `larger_again` and a `retry`. When the larger one cannot start, the answer is the same way as before.
- **When it is offered:** five minutes of playing without a stall, and the line has shown 1.5 times the bits of the larger picture. Against a
  picture that jumps back and forth: when the larger one stalls within 15 minutes, the next offer takes 15 good minutes; when that one stalls
  too, there is no other in this play. One that held for 15 minutes counts as good, and everything begins anew. No offer in the last three minutes, nor above
  the limit of the person, nor above the `quality` while that counts.
- `lineBits` in a progress report, optional: the bits a second the player gets **while it loads**, as it measured them (hls.js
  `bandwidthEstimate`, AVPlayer's `observedBitrate`). Send it if the player has it: a small picture needs so little that the server often
  cannot see what else the line could do, and without that it offers nothing. It also shows a slow line that the server cannot see behind buffers or a proxy: with a figure under 1.2 times
  what the picture needs, a stall is put down to the line. It counts for 60 seconds.
- `stalls` in a report is the count in this session so far; a higher number than before starts the five minutes again.

Answer:

```json
{
  "contract": 1,
  "sessionId": "8f2c...",
  "titleId": 45,
  "versionId": 0,
  "versions": [
    { "versionId": 0, "name": null, "width": 3840, "height": 2160, "codec": "hevc", "hdr": "hdr10", "sizeBytes": 61000000000, "bitrate": 62000000 },
    { "versionId": 7, "name": "For iPhone, iPad and Mac", "width": 1920, "height": 1080, "codec": "hevc", "hdr": "hdr10", "sizeBytes": 6100000000, "bitrate": 6200000 }
  ],
  "method": "remux",
  "reasons": ["container_not_supported", "audio_codec_not_supported"],
  "video": { "action": "copy", "index": 0, "codec": "h264" },
  "audio": { "action": "convert", "index": 1, "codec": "aac", "from": "dts", "channels": 2 },
  "duration": 180.0,
  "start": 0.0,
  "urls": { "hls": "/stream/6b1e.../master.m3u8", "file": null, "subtitle": null, "fonts": ["/stream/6b1e.../fonts/0-font.ttf"] },
  "tracks": {
    "audio": [{ "index": 1, "language": "eng", "title": "Surround", "codec": "dts", "channels": 6, "default": true, "forced": false,
      "plan": { "action": "convert", "index": 1, "codec": "aac", "from": "dts", "channels": 2 } }],
    "subtitles": [{ "index": 2, "language": "eng", "title": null, "codec": "subrip", "default": false, "forced": false, "plan": null }]
  },
  "chapters": [{ "start": 0.0, "end": 92.5, "title": "Intro" }],
  "marks": [{ "kind": "intro", "start": 0.0, "end": 92.5, "to": 92.5, "source": "chapters" }],
  "skip": { "recap": "ask", "intro": "ask", "credits": "ask", "preview": "ask" },
  "retry": null
}
```

- `versionId`: what is played, 0 for the original. `versions`: what the person may choose from, the
  original first with `name` null (write "Original"); `name` is the profile's, as the admin wrote it.
  `hdr` is null for an ordinary picture; `bitrate` is in bits per second and may be null. With only the
  original in it, a client shows no choice.
- `method`: `direct` (play `urls.file`), `remux` or `transcode` (play `urls.hls`).
- `reasons` (fixed codes): `container_not_supported`, `video_codec_not_supported`,
  `video_bit_depth_not_supported`, `hdr_not_supported`, `video_resolution_not_supported`,
  `audio_codec_not_supported`, `audio_channels_not_supported`, `audio_track_chosen` (the chosen sound is not the
  one the file starts with, and the client names no `mkv`), `bitrate_over_limit`, `quality_chosen`,
  `subtitle_burn_in`, `keyframes_not_read`, `previous_failed`, `failed_before`, `stalled` (it kept stopping), `line_slow` (with `stalled`: the line
  was the limit), `larger_again`. New codes may be added; a client shows an unknown code as
  it is.
- `video` when converted also has `height`, `bitrate` and `toneMap`; `audio` has `atmos` (whether the
  client gets Atmos); `subtitle` says `client` (draw `urls.subtitle`), `convert` (WebVTT, in the
  playlist and at `urls.subtitle`) or `burn` (in the picture). Tracks have `atmos` when the file's
  track carries it.
- `video.dolbyVision`: 5 or 8 when the copied picture keeps its Dolby Vision; only for a client whose
  `hdr` for that codec has `dovi`. Profile 7 is sent as its HDR10 base layer.
- `tracks.audio[].plan`: what the server does with that track when it is chosen, in the shape of
  `audio`; null for direct play. For a client that changes sound inside the stream.
- `chapters`: seconds on the player's timeline, `title` may be null; empty when the file has none.
- `marks`: parts to offer to skip, `kind` one of `intro`, `recap`, `credits`, `preview`. More kinds and
  sources may come. How they are skipped: see "Skipping" below.
- `next`: the next episode with a file (`itemId`, `name`, `seasonNumber`, `episodeNumber`), or null.
  A client shows Up next near the end and starts it when the episode ends.
- `reasons` may also hold `server_busy`: the server lowered the quality to fit what it can convert.
- `reasons` may also hold `server_slow`: converting this file larger was too slow a moment ago,
  or the server expects it to be (a Dolby Vision 5 film larger than 1080p begins at 480p on a machine
  that is slow with it).
- A conversion that cannot keep up ends instead of stuttering without end: when it is slower than
  watching and the viewer has less than 12 s left, further pieces (`.m4s`) are answered 409
  `too_slow`. Start again from there: with `previous` and `failed`: `stalled`, or simply anew, the
  server makes a smaller picture (1080p, 720p, 480p; it remembers for 10 minutes what was too slow).
  When 480p was too slow as well, the start is answered 409 `not_playable` with a sentence that says
  so; show it. The same when converting the file failed in the server twice within 10 minutes and the
  client did not send `previous`. After those 10 minutes the server tries again: it never refuses a
  file for what it is.
- The start itself can take longer for a Dolby Vision 5 film larger than 1080p on such a machine: the
  server makes the first pieces before it answers, usually for 5 to 15 s and never more than about 25.
  Then it answers as always, with a stream whose beginning is made, or with 409 `not_playable` and the
  sentence. Show that it is loading, and give the request at least 40 s. A client that closes the
  request ends the try. For an hour after a try that was too slow, films as large or larger are
  answered `not_playable` at once; after a try that went well, the viewer's own `quality` counts.
- Error codes: `not_found` (no file, or a library the user may not see), `not_playable`,
  `streaming_off`, `ffmpeg_missing`, `not_ready`, `stream_failed`, `server_busy` (503: the server is
  converting as much as it can; try a lower quality or later), `no_way_left` (409, see `previous`),
  `too_slow` (409, only for pieces of a stream).

### Skipping intro, recap and credits: **built** (0.2.0-pre.14)

With `skip_marks` in `capabilities`. `marks` stays as it is and gets two more fields, here and in the device downloads; `skip` is new in
the answer to a start:

```json
"marks": [
  { "kind": "recap", "start": 0.0, "end": 61.2, "to": 61.2, "source": "chapters" },
  { "kind": "intro", "start": 61.2, "end": 151.0, "to": 151.0, "source": "sound" },
  { "kind": "credits", "start": 1310.4, "end": 1400.0, "to": null, "source": "sound" }
],
"skip": { "recap": "ask", "intro": "always", "credits": "ask", "preview": "ask" }
```

- `to`: where skipping goes, in seconds on the player's timeline. Null: nothing follows, so it goes to the `next` episode (offline: the next
  one on the device). When a scene comes after the credits, `to` is where it begins. Null and no next episode, as for a film: nothing is
  offered, and the credits play to their end.
- `source`: `chapters` (the names in the file), `sound` (the same sound in several episodes of the season, found at night) or `service`
  (from outside; only when an admin switched it on). For an info view; a client shows an unknown one as it is. Marks are in order and do not overlap.
  An episode may have none, and may have them the next day.
- `skip`: what the person wants for each kind. A kind that is missing or a value that is not known: `ask`.
  - `never`: no button. For `credits`, Up next comes 30 s before the end, as without a mark.
  - `ask`: a button while the mark plays: "Skip intro", "Skip recap", "Skip preview". For `credits` with `to` null it is Up next, with "Play now";
    by itself the next episode starts when this one has ended. For `credits` with a `to`: "Skip credits".
  - `always`: the player goes to `to` by itself when playing runs into the mark, or begins at the start of the item and a mark is there. It says so
    for about 5 s ("Intro skipped") with a way back. For `credits` with `to` null it starts the next episode at once, also with the way back.
- Each mark is skipped by itself at most once for one play. Never when the person moved into it by hand or went back, nor when playing goes on
  inside it.
- Two marks may touch: after a jump the next one counts at once, so recap and intro can go in one.
- A client that goes to the next episode from the credits sends a last report with `"state": "ended"` and the position. In or after a `credits` mark
  this counts as watched, also before the "Watched after" setting. Without that report, leaving in the credits counts by the setting only.
  It must arrive before the session is ended. A `position` in the `DELETE` after it is ignored (0.2.0-pre.16): the episode does not come back
  into Continue watching. The way back into the credits starts a little after the beginning of the mark, else `always` skips
  them again.

**The person's choice** is in their preferences, the same on every device; a child's profile has its own:

- `GET /api/v1/auth/preferences`: `{"preferences": {"skip": {"intro": "always"}, ...}}`. Only what was chosen is there; the rest is `ask`.
- `PUT /api/v1/auth/preferences` with `{"skip": {"intro": "always"}}`: changes the kinds named and nothing else, and answers with all of them. 400
  for a value other than `never`, `ask` and `always`, or a kind other than these four.
- `skip` in the answer to a start holds all four, so a player needs no second call. Offline a client uses the last it knows.

In the web app the choice is on My settings, one line for each kind, and in the player's menu, where a child's profile finds it too. How the
server finds the marks: `engine.md`, "Openings and credits".

### Subtitles and sound that hold for the whole show (0.2.0-pre.18)

With `track_choices` in `capabilities`. Who picks a subtitle or a sound in one episode gets it in every episode, on every device. The
server keeps the choice for each profile and title (a show, or a film) as what was chosen, never as a track number, because files differ.
Everything here is added. A start without `remembered` is what it was before.

**1. Every track says what it is.** `tracks.subtitles[].kind`: `full`, `forced` (signs, songs and foreign lines only) or `hearing_impaired`.
`tracks.audio[].kind`: `main`, `commentary` or `described` (for the blind). The server reads it from the file's marks and the track's title.
The tracks of device downloads have it too.

**2. When the person picks a track in the menu,** the client says so, whatever else it does (a new start, or a change inside the stream):

```json
PUT /api/v1/play/titles/{titleId}/choice
{ "subtitle": { "language": "eng", "kind": "full", "title": "Full subtitles" }, "audio": { "language": "jpn", "kind": "main", "title": null } }
```

- `titleId` is in the answer to the start. `language`, `kind` and `title`: copy them from the track in `tracks`. `language` may be null, as in the track; `kind` left out is `full` or `main`;
  `title` only decides between two tracks that are alike otherwise.
- `"subtitle": "off"`: no subtitles, a choice like any other. `null`: forget the choice, the show is as never chosen for. Left out: unchanged.
  The sound cannot be `off`.
- Only for what the **person** picked, never for what a client or the server picked by itself. It holds from there on, in whichever episode it was made.
- `at`, optional (unix seconds): when it was made, for a choice made offline. One older than what is kept changes nothing.
- Answer: `{"choice": {"titleId": 45, "subtitle": ..., "audio": ..., "updatedAt": ...}, "remember": true}`. With `remember` false the person has switched
  remembering off, and nothing was kept. 404 for a title the person may not see; 400 for an unknown `kind`.
- `GET /api/v1/play/choices`: `{"remember": true, "choices": [...]}`, all of this profile, for a client that plays downloads offline.

**3. The first start of an item** (Play, the next episode) has `"remembered": true` and no `audioTrack` and `subtitleTrack`. The server then puts in what
fits best in this file. A track that is named in the start always counts before it.

Every **further start in the same play** (another quality, `previous`, a new track) leaves `remembered` out and names the tracks that play now, as
before; no `subtitleTrack` then means no subtitles. So "off" stays off.

**4. The answer** is as always: play `audio.index`, show `subtitle`. Besides, `choice` says how they came about; it is null without `remembered`:

```json
"choice": {
  "subtitle": { "wanted": { "language": "eng", "kind": "hearing_impaired", "title": null }, "from": "show", "match": "language", "track": 3 },
  "audio": { "wanted": { "language": "jpn", "kind": "main", "title": null }, "from": "show", "match": "exact", "track": 1 },
  "message": "This file has no English subtitles for the hard of hearing. Other English subtitles are shown."
}
```

- `subtitle` and `audio` are each null when the person never chose and has no default: then everything is as before, and a client may still do what it did by
  itself, such as showing a forced track.
- `wanted`: the choice, or `"off"`. `from`: `show`, or `default` (the person's default language).
- `match`: `exact` (language and kind), `language` (the same language, another kind), `none` (nothing fits: no subtitles, and the sound as if never chosen),
  `off`. `track`: the number in `tracks`, null for `none` and `off`.
- `message`: one sentence when the choice for this show is not met exactly, or when subtitles are left out because the picture would have to be converted for
  them; else null. That a file lacks a default language is not told, nor that `hearing_impaired` stands in for `full`: it has every line too. Show it for some seconds; nothing has to be pressed.

**How the best track is found** (a client that plays offline does the same with `tracks`):

1. The same language (`en`, `eng` and `en-US` are one) and the same kind. Among several: one the device draws itself, or that the server sends as text,
   before one that must be drawn into the picture; then the same `title`; then the file's default; then the first.
2. The same language, another kind: `hearing_impaired` for `full` and the other way round first, `forced` last; for `forced`, `full` first. Commentary and
   described sound are never taken in place of `main`.
3. Nothing.

**No conversion because of it:** a track that must be drawn into the picture is taken only when the person chose subtitles for this show and no track of that
language except `forced` can be drawn by the device. When the server cannot convert at that moment, it plays without subtitles and says so in `message`, instead of refusing. For
a default language it is never taken.

**The settings of the person,** the same on every device, each child's profile with its own:
`PUT /api/v1/auth/preferences` with `{"tracks": {"remember": true, "subtitle": {"language": "eng", "kind": "full"}, "audio": {"language": "jpn"}}}`. Only what is named changes.

- `remember`: keep the choice for each show; true when nothing was chosen. With false every episode starts with the defaults. What was kept is not deleted
  and counts again when it is switched on.
- `subtitle`: for shows never chosen for: a language and kind, `"off"`, or null (as before). `audio`: a language, or null.

### Small pictures while seeking (built, 0.2.0-pre.15)

With `previews` in `capabilities`. The answer to a start has `previews`, null when there are none (yet: they are made at night):

```json
"previews": {
  "url": "/stream/{t}/previews/{n}.jpg", "interval": 10.0, "count": 540,
  "width": 320, "height": 180, "columns": 10, "rows": 10,
  "playlist": "/stream/{t}/previews/index.m3u8"
}
```

- For an app that draws its own bar: `url` is a sheet of `columns` by `rows` pictures, `{n}` to be replaced by its number from 0. The picture for
  second `s` is number `p = min(floor(s / interval), count - 1)`: on sheet `floor(p / (columns * rows))`, column `p % columns`, row
  `floor(p / columns) % rows`. The last sheet may be black after the last picture. `{t}` is filled in already, only `{n}` is left.
- Take `interval`, `count` and the sizes from the answer. Today a picture is always 10 s apart and 320 wide (a film that is higher than wide:
  320 high); the height follows the shape the film is shown in. The picture itself may be from a few seconds before or after, as only keyframes
  are shown. A film shorter than 10 s has one.
- How the server makes them, and in what order: `engine.md`, "Small pictures while seeking".
- For AVPlayer: `master.m3u8` has `EXT-X-I-FRAME-STREAM-INF` when there are pictures, so the system's own player shows them by itself. For a
  file played as it is there is no master playlist; `playlist` is the I-frame playlist alone, for an app that wants to use it.
- A sheet may take a second when nobody asked for it before. Fetch the one around the finger first. 404: show none.
- **Device downloads** have the same object once the pictures are there, `url` under `/stream/offline/{token}/previews/{n}.jpg` and `playlist` null.
  A device that wants them offline fetches `ceil(count / (columns * rows))` sheets (about 700 KB each) with the file. They may come later than the
  file: a night after, at the next `GET /play/downloads`.
- In a child's profile the same. Only added fields: `contract` stays 1.

### Change: `PATCH /api/v1/play/sessions/{id}` (not built yet: a client starts a new session at its position meanwhile)

Body: any of `audioTrack`, `subtitleTrack`, `quality`. Same answer as Start. In draft 1 every audio
track is already in the master playlist, so a client switches audio itself without asking.

### Report: `POST /api/v1/play/sessions/{id}/progress` **built**

Every 10 s while playing, every ~45 s while paused (`"paused": true`), and at pause, seek, stop and leaving:

```json
{ "position": 1350.2, "state": "playing", "paused": false, "stalls": 0, "stallMs": 0 }
```

Keeps the session alive (an active session with no request or report for 90 s is ended; a paused session stays alive while paused heartbeats continue, up to 12 hours, and 30 minutes without them; after a pause of 2 minutes its conversion stops and its room is free for others, and it starts again by itself at the next segment request), saves the resume
position, and marks the item watched at the "Watched after" setting (90 percent by default) through
the same path as a watch on Plex or Jellyfin, so delete-after-watching applies. Answer:
`{"watched": true}` the first time the mark is passed.

When the player gives up: `"state": "failed"` with `"failure": {"codes": ["AVFoundationErrorDomain -11819"],
"way": "chosen"}` (`way`: chosen, again, soundConverted or allConverted). It goes to the server's log as
`play failed`; the position is not stored. To be given another way of playing, start again with `previous`.

### End: `DELETE /api/v1/play/sessions/{id}` **built**

Stops ffmpeg and removes the session's pieces.

### Now playing: `GET /api/v1/play/sessions` **built**

An admin sees every session, a user their own: `sessionId`, `userId`, `itemId`, `mediaFileId`, `versionId`,
`method`, `reasons`, `position`, `duration`, `seconds`, `counters` (`ffmpegRuns`, `segmentsMade`).
The event stream sends `playback` events when sessions start and end.

### Resume: **built**

- `GET /api/v1/play/positions/{itemId}`: `{"position": {"itemId", "position", "duration", "updatedAt"}}`,
  or `null` when not started or already watched.
- `PUT /api/v1/play/positions/{itemId}` with `{"position", "duration"}`: for clients that play a file
  some other way.
- `GET /api/v1/play/continue`: the person's items in progress, newest first. Each has the title's
  `titleId`, `titleName`, `posterPath`, and `itemName`, `seasonNumber`, `episodeNumber`.
- `GET /api/v1/play/next-up`: for each series watched lately, the next episode with a file that
  the person has not watched or started, in the same shape.
- `GET /api/v1/play/home`: the watch-first home, `{"rows": [{"id", "heading", "tiles": [...]}]}`, in the
  order to show, empty rows left out. A tile: `titleId`, `titleName`, `titleKind`, `year`,
  `posterPath`, `backdropPath`; for an item to play also `itemId`, `itemName`, `seasonNumber`,
  `episodeNumber`, `position` (seconds to start at), `duration`; `playable` (a file is here);
  `state` when not (`wanted`, `downloading`, `not_on_disk`, `unavailable`, `upcoming`) with
  `airDate`; `note` (a short line such as "Season 2 · 10 episodes") and `progress` (0 to 1). The rows
  are in `home.md`. A client that wants its own layout may pick rows by `id`.
  `?library=ID` keeps every row to one library the person may see (404 otherwise); without it,
  libraries the person switched off are left out of every row.
- `GET /api/v1/play/library`: titles as a list, in the tiles of Home:
  `{"tiles": [...], "total": 412, "nextCursor": "60"}`, `nextCursor` null on the last page. All optional:
  - `library` (404 when the person may not see it; without it, all but the ones switched off),
    `q` (part of a name, also the original and other names), `genre`, `person` (a TMDB id or part of a
    name), `year`, `watched` (`yes`, `started`, `no`), `show=all` (titles without a file too) or `show=missing`
    (only those).
  - `sort`: `name` (the default), `added`, `year`, `rating`, `played` (last watched by this person);
    `order`: `asc` or `desc` (by itself A to Z for `name`, the most first for the others). What is not
    known comes last.
  - `limit` (60, at most 200) and `cursor` (the last `nextCursor`; keep the other parameters).
  - A tile's `progress` is 1 when all is watched; a series has `note` "3 of 10 watched" in between.
    Specials and episodes still to come do not count.
  - With `show`, a title without a file has `state`: `downloading`, `wanted` (being searched for),
    `unavailable` (searched for, nothing found), `deleted`, `upcoming` (nothing of it is out yet) or
    `not_on_disk`. `airDate` is the day a film comes out or the next episode airs, when that is still to
    come. A series has `note` "8 episodes" or "3 of 8 on disk" when it has no "watched" note. By `added`,
    a title without a file is sorted by the day it was added.
- `GET /api/v1/play/library/filters[?library=N]`: `{"genres": [{"name", "count"}], "years": [1937, 2026],
  "sorts": [...]}`, from titles with a file. `years` is null when there are none. After an update the
  server fetches genres, ratings and people over some hours; until then titles lack them.
- **The library's sort and filters (built, 0.2.0-pre.15).** With `library_views` in `capabilities`:
  - `GET /play/library` also takes `year=1990-1999` (a range, either end may be left out: `2020-`), `rating=7` (at least so much, 0 to 10; titles
    without a rating are left out) and `genre` more than once in one parameter, with `|` between (`Comedy|Drama`: both). `year=1999` stays.
  - `GET /play/library/letters`, with the same parameters as the list (without `sort`, `cursor`, `limit`): `{"letters": [{"letter": "A", "at": "0",
    "count": 41}, ...]}` for the list by name from A to Z. `at` is a `cursor` for the list: the first title of that letter. Only letters that
    have titles. `#` is for what begins with a digit or a sign, in front; letters with accents count as the letter without, and a name in
    another script is under `…` at the end. "The" is left out, as in the order.
  - `GET /play/library/filters` also has `"decades": [{"from": 1990, "count": 120}, ...]`, the newest first.
  - **Remembered** for each person and library, the same on every device; a child's profile has its own: `libraryViews` in
    `GET /auth/preferences`: `{"libraryViews": {"3": {"sort": "added", "order": "desc", "genre": "Comedy", "watched": "no"}, "all": {...}}}`. The key is
    the library's id, or `all`. A value holds any of `sort`, `order`, `genre`, `year`, `rating`, `watched`, each as the list takes it, as text.
    `PUT /auth/preferences` with `{"libraryViews": {"3": {...}}}` takes the place of the view of that library and leaves the others; null
    forgets it. 400 for a name or a value the list does not take.
  - **Discover, titles that are here already:** `discoverShowOwned` in the same preferences, `true` or `false`, the same on every device; a child's
    profile has its own. Missing means `false`: the lists of Discover leave out what is here. `PUT /auth/preferences` with
    `{"discoverShowOwned": true}` changes only this. The server only keeps the choice: an app
    sends it with each list as `owned=show` or `owned=hide`. What is found by words shows them by itself, and hiding them there is not kept.
- `GET /api/v1/play/titles/{id}/play[?season=N]`: what the series' Play button does,
  `{"play": {"action": "continue" | "next" | "start" | "again", "tile": {...}}}` or `{"play": null}`.

### The record of plays: **built**

The server keeps one row for one sitting: who, what, when, how many seconds were really watched, the
device, inside or outside the home, and how it was played. It comes from the progress reports, so a
client that sends none leaves no trace; a new stream of the same item on the same device within half
an hour goes on in the same row. The name of a device is the one it signed in with.

An admin gets everyone's plays, a user only their own, whatever `user` says.

- `GET /api/v1/play/history`: `{"plays": [...], "total", "seconds", "nextCursor"}`, newest first.
  All optional: `user`, `q` (a part of the title's or episode's name), `title`, `library`, `device`
  (its name), `from` and `to` (Unix seconds: still going on at or after `from`, begun before `to`),
  `method` (`direct`, `remux`, `transcode`, or `original` for the first two), `finished` (`true`,
  `false`), `cursor`, `limit` (50, at most 200). `total` and `seconds` count every play that fits.
  A play: `id`, `userId`, `userName`, `titleId` (null when the title is gone or may not be seen),
  `titleName`, `itemName` ("S01E02 Name", null for a film), `startedAt`, `endedAt`, `seconds`
  (watched, without pauses), `position`, `duration`, `finished`, `device`, `remote`, `method`,
  `reasons`, `videoCodec`, `height`, `hardware`.
- `GET /api/v1/play/history/filters`: `{"users": [{"id", "name"}], "libraries": [{"id", "name"}], "devices": ["name"]}`,
  what there is to choose from.
- `GET /api/v1/play/history.csv`: the same filters, every play that fits, as a file. Times in UTC.

The server's log has one line for each: `play started`, `play stopped` and `play failed`, always with
`user`, `title` and `device`.

### Finding, adding and asking: **built**

These calls are older than this contract; an app may rely on what is written here. "Anyone" is every
person signed in, and always only for the libraries they may see: another library is a 404.

| Call | Who | What |
|---|---|---|
| `GET /api/v1/auth/me` | anyone | `user` (with `role`: `admin` or `user`), `streaming`, `capabilities`: names of what this server can do beyond the first version. `request_items`: `itemIds` works for a series; `offline_downloads`: device downloads and offline sync; from 0.2.0-pre.14 on `play_retry` (the server gives the next way after a failure) and `skip_marks` (`to`, `source` and `skip`), from 0.2.0-pre.15 on `previews` and `library_views`, from 0.2.0-pre.17 on `discover` (see Search and Discover), from 0.2.0-pre.18 on `track_choices`, from 0.2.0-pre.19 on `play_larger` (the offer of a larger picture after a stall), from 0.2.0-pre.24 on `embedded_subtitles` (`subtitles.embedded` in the profile). From 0.2.0-pre.20 on, only for an admin and not in a child's profile: the names that begin with `admin_`, see [admin.md](admin.md) |
| `GET /api/v1/libraries` | anyone | The libraries to choose from, in the person's order: `id`, `name`, `kind` (`movie`, `series`, `anime`, `music`), `shownInAll` (false: the person hides it) |
| `GET /api/v1/search?kind=&q=&page=` | anyone | `kind`: `movie`, `series`, `anime`, `music`. A result: `tmdbId`, `kind`, `name`, `year`, `overview`, `posterPath`, `rating`, and `titleId` with `state` when it is in the catalogue |
| `GET /api/v1/discover` | anyone, not a child's profile | Lists and search beyond the library, with filters: see Search and Discover. An app that knows `discover` uses this and no longer `GET /search`, which stays as it is |
| `GET /api/v1/discover/{kind}/{tmdbId}` | anyone | One result in full |
| `GET /api/v1/titles/{id}` | anyone | A title with its `items`: `state`, `airDate`, and `progress` (0 to 1, null when not known) while `state` is `downloading` |
| `POST /api/v1/requests` | anyone | Ask for a title: see below |
| `GET /api/v1/requests` | anyone | The person's own that run, with `activeJitTitles` of `activeTitleLimit`; an admin gets all with `?all=true` |
| `GET /api/v1/requests/pending` | anyone | The ones that wait for an admin: own, or all for an admin. `episodes` (["S01E04"]) when it is not for the whole series |
| `DELETE /api/v1/requests/{id}` | its owner, an admin | Take it back. Files that are here stay |
| `POST /api/v1/requests/{id}/approve`, `.../decline` | admin | Allow it, or turn it down |
| `POST /api/v1/titles` | admin | Add a title without asking for anything: `{"tmdbId", "kind", "libraryId"}` |
| `POST /api/v1/items/{id}/search` | admin | Search for one film or episode now: `{"jobId", "searching": 1}`; 0 when it has a file or a download |
| `POST /api/v1/titles/{id}/search` | admin | The same for all of it, or `{"season": 2}` |

| `GET /api/v1/titles/{id}/import-files` | admin | What was put in the title's folder by hand: `{"scan": {"folder", "folders", "titleFolders", "files"}}`. `titleFolders`: `{"path", "folders": [{"path", "season", "exists"}], "complete"}`, the title's own folder (`season` null) and one for each season (0: specials) when the library has season folders; each `path` starts with the library's folder |
| `POST /api/v1/titles/{id}/import-folders` | admin | Make the ones of `titleFolders` that are missing: `{"made": 3, "titleFolders"}`, `made` 0 when all were there. Empty, they stay for at least 30 days. 400 with a sentence when the library's folder is missing or cannot be written in |

So the button is "Add" for an admin and "Request" for the rest, and both may send `POST /requests`.

`POST /api/v1/requests` takes `titleId`, or `tmdbId` with `kind` and, to choose the library,
`libraryId` (else the default one for that kind). For a series, one of:

- nothing more: the whole series, as the library is set up;
- `scope`: `{"seasons": [1, 2], "onlyNew": false, "specials": false}`;
- `itemIds`: only these episodes. A server without `request_items` in `capabilities` ignores this and
  requests the whole series: check first. An open request of the person for the series gets them added.
  An episode that has not aired is fetched when it has.

Answer: `{"request": {"id", "state", "itemIds", "onlyItems", ...}}`. `state` is `pending` when an admin has to
allow it first (a setting), else `active`. With that setting, more episodes than were allowed become a
second request that waits; once allowed, the two are one, with the `id` of the first. 409 `limit_reached`
when the person has as many titles in progress as they may.

### Pictures of people: **built**

With `avatars` in `capabilities`. `user.avatar` in `GET /api/v1/auth/me` and in the admin's
`GET /api/v1/users` is `null` (show the first letters of the name) or `{"id", "url"}`.

- `GET <url>`: a JPEG of 256 by 256, signed in. A new picture has a new id, so keep it as long as you like.
- `GET /api/v1/avatars/ready`: `{"avatars": [{"id", "url"}]}`, the ready-made ones.
- `PUT /api/v1/auth/avatar`: the picture as the body (JPEG, PNG or WebP, at most 10 MB), or JSON
  `{"ready": "cat"}`. Answer: `{"avatar": {"id", "url"}}`. The server cuts the middle square, turns it
  upright and encodes it anew, so the place it was taken does not stay in it. 415 `not_a_picture` for
  anything else, HEIC as well: an app sends a JPEG. 413 when the file is too large.
- `DELETE /api/v1/auth/avatar`: no picture.

### Search and Discover (0.2.0-pre.17)

With `discover` in `capabilities`. Two pages, with these names in every client: **Search** finds only what is in the person's libraries and never asks
anything outside; **Discover** is everything else. Everything here is added; the older calls stay as they were.

**Search: `GET /api/v1/play/library`**, as described above, with what is new marked:

| Filter | Parameter |
|---|---|
| Words | `q` |
| Kind | `kind`: `movie`, `series` or `anime`. **New.** Anime is a series in a library for anime. Artists are not in this list |
| Library | `library` |
| Genre | `genre`: names from the filters, `Comedy\|Drama` for both |
| Year from, to | `year`: `1990-1999`, `2020-`, `-1950`, `1999` |
| Watched | `watched`: `yes`, `started`, `no` |
| Downloaded | nothing: only what is here; `show=missing`: only what is not; `show=all`: both |
| Order | `sort` and `order` |
| Pages | `cursor` and `limit`; `total` is exact |

- `GET /play/library/filters` and `GET /play/library/letters` take `kind` and `show` too (**new**), so that they fit the list. The filters also have
  `"kinds": [{"kind": "movie", "count": 120}, ...]` (**new**): only the kinds that have titles, counted without regard to `kind` itself.
- The field says "Search your library". When nothing is found, one button "Look in Discover" opens Discover with the same words and, when one is
  chosen, the same kind. A child's profile has Search, without that button.

**Discover: `GET /api/v1/discover`**. All optional:

| Parameter | |
|---|---|
| `kind` | `movie` (the default), `series`, `anime` (animation made in Japan) or `music` |
| `q` | Words. With words everything is searched, and `list` is not looked at |
| `list` | `trending` (this week, the default), `popular` (everything, the most popular first), `upcoming` (coming soon: from tomorrow on), `on_the_air` (only series and anime: an episode within 7 days before or after today), `recommended` (from what the person watched and requested) |
| `genre` | The number of a genre, `35\|18` for both. The numbers of films and series differ |
| `year` | As in the library: `1990-1999`, `2020-`, `-1950`, `1999`. By the first day of the film or the series |
| `rating` | At least so much, 0 to 10. Titles with fewer than 10 votes are left out then |
| `sort` | `popular`, `rated` (the best first) or `newest` (the latest first; in `upcoming` the next to come first). Left out: the list's own order; with words the best match first |
| `owned` | `hide` or `show` what is here already (`status` `in_library`). Left out: `hide` in the lists, `show` with words |
| `cursor` | The last `nextCursor`; keep the other parameters. A page has at most 20 titles |

```json
{
  "results": [
    { "kind": "movie", "tmdbId": 101, "name": "A Made Film", "year": 2020, "overview": "...", "posterPath": "/a.jpg",
      "rating": 7.4, "titleId": 12, "state": "downloading", "status": "downloading" }
  ],
  "nextCursor": "2.4",
  "total": 57,
  "among": null,
  "hidden": 3,
  "basedOn": null,
  "configured": true
}
```

- `status`, always one of: `in_library` (at least one file is here), `downloading`, `requested` (asked for or searched for), `waiting` (the request waits
  for an admin; seen by who asked and by admins) or `none`. The first that fits, in this order: a series with some episodes here is `in_library` also while others
  are downloaded. `titleId` is there whenever the title is in the catalogue: it opens the title. It can be there with `none`, when a title was added without
  being asked for, or its files were deleted. A title in a library the person may not see is `none` without `titleId`. `state` is the older, finer word.
- **Pages are honest.** `nextCursor` null: that was all. Otherwise the next page has at least one title. A page may have fewer than 20. `cursor` is not a number to count with.
  A title may come twice when TMDB's list moves in between: a client leaves the second one out by `kind` and `tmdbId`.
- `total`: how many titles there are in all, or null when it is not known (a long list from which titles that are here are left out). Show no number then.
- `hidden`: how many titles were left out of this page because they are here.
- **Who applies the filters.** TMDB does for `popular`, `upcoming`, `on_the_air` and every list of anime except `recommended`: they are complete, up to the first 10,000
  titles. TMDB's search by words, its trending list and its recommendations take no filters (the search only a single year). There the server
  applies kind `anime`, `genre`, `year`, `rating` and `sort` itself, to the first 200 titles TMDB gives. When TMDB had more than those,
  `among` is `200`: the client may say "Among the first 200". Otherwise `among` is null. Without any of these filters words and trending go on past 200.
- `rated` leaves out titles with fewer than 200 votes in the lists TMDB filters (not in `upcoming`), and `newest` those with fewer than 5 and those to come (in `upcoming` neither). Where the server sorts,
  nothing is left out; titles with fewer than 10 votes come last in `rated`.
- `basedOn`: only for `recommended`: from how many of the person's titles the list was made. 0: "Watch or request something first". There `hide` also leaves
  out what the person has watched and is not here any more. What they saved for later is never in it.
- **Music:** `kind=music` with `q` gives artists as today, on one page: `mbid` instead of `tmdbId`. The other parameters are not looked at, and without `q` it is empty.
- When a list with filters is empty and it is not `popular`, offer to look in `popular`: that is everything.
- The server keeps TMDB's answers for an hour, so a filter that is changed back and forth costs no new call there. An app need not keep them itself.
- Errors: 400 for a value that is not listed here; `not_configured` when there is no TMDB key (as for `GET /search`); 403 `child_profile` in a child's profile.

**`GET /api/v1/discover/filters?kind=`**: what there is to choose from:
`{"lists": ["trending", "popular", "upcoming", "recommended"], "sorts": ["popular", "rated", "newest"], "genres": [{"id": 35, "name": "Comedy"}]}`. For `music` all
three are empty. An unknown list or order in it is left out by the client. 403 in a child's profile.

Asking for a title stays `POST /requests`.

### Children's profiles: **built**

With `profiles` in `capabilities`. A profile is under an account and has no sign-in of its own. The
server ties it to the device's token or the browser's session, so there is no header to send and a
child's device cannot name another profile. What a child watched, where it stopped, its history and
its picture are its own. `GET /api/v1/auth/me` has `profile`: null in the account itself, else
`{"id", "name", "child": true}`, and `user` is then the child (its own `id`, `role` `user`).

- `GET /api/v1/profiles`: `{"profiles": [{"id", "name", "avatar", "child", "locked", "current"}], "leavePinNeeded", "pinSet"}`,
  for "Who's watching?". The first, `id` 0, is the account itself; `locked`: it asks for the PIN. With
  one entry there is nothing to choose. Outside a child's profile the children also have `maxAge`,
  `showUnrated` and `libraries` (null: all the account sees).
- `POST /api/v1/profiles/{id}/enter` with `{"pin"}`: 200 with the same list. The PIN is asked to enter the
  account (0), and to go from one child's profile to another; not from the account to a child's. 403
  `pin_needed` without one; 403 `wrong_pin` with `triesLeft` and `lockedUntil` (Unix seconds, null while
  there are tries left). After five wrong ones each further one waits, a minute first and an hour at
  most. Load everything anew after a change of profile.
- A new sign-in is always in the account itself: signing in with the password is the way out when the
  PIN is locked. An app for a shared TV shows the choice when it starts.
- From the account only: `PUT /api/v1/profiles/pin` with `{"pin", "current"}` or `{"pin", "password"}` (4 to 8
  digits; the first time only `pin`); `POST /api/v1/profiles` and `PUT /api/v1/profiles/{id}` with `{"name",
  "maxAge", "showUnrated", "libraries", "avatar"}` (409 `pin_not_set` before there is a PIN);
  `DELETE /api/v1/profiles/{id}`, which signs out every device and browser that is in it.

In a child's profile the server refuses every call with 403 `child_profile` except: `auth/me`,
`auth/preferences`, `events`, `images`, `avatars`, `libraries`, `notices`, `titles` and one title, marking as
watched, everything a player needs under `play/` (home, library, positions, sessions, history, offline sync, and downloading titles already in the library, with trying such a download again), `profiles`
and entering one. So no searching beyond the library, no adding, no requests, no settings. Titles of
other libraries, titles rated above `maxAge`, and titles without a rating (unless `showUnrated`) are a 404
and are left out of every list. Ratings are fetched over some hours after an update; until then a
title counts as unrated.

### Offline device downloads and reconnect sync: **built**

With `offline_downloads` in `capabilities`. Scoped to the signed-in person and device (`Authorization: Bearer <token>`).

- `POST /api/v1/play/downloads`: queue a movie, episode, season, whole series, or smart "Next N unwatched" rule for local device storage:
  `{"itemId": 123, "titleId": 45, "scope": "movie" | "episode" | "season" | "all" | "unwatched", "seasonNumber": 2, "keepCount": 5, "quality": "original" | "1080p" | "720p" | "480p", "profile": {...}}`.
  - When any requested movie or episode is not on the server yet, the server automatically requests and downloads all missing aired items (bypassing the 3-episode just-in-time `keep_ahead` cap) and holds the files from just-in-time deletion until the device finishes transferring them (`POST .../complete`). In a child's profile the server requests nothing: only what is on disk, in a library and within the age limit of the profile, is downloaded. Of a season or a list of episodes the child gets those that are there. When none is, the answer is 403 `child_profile`, as for a single missing item. A title the profile may not see is 404, as before.
  - `leftOut`, only in the answer of this `POST`: the episodes a child's profile asked for and did not get: `[{"itemId", "itemName", "seasonNumber", "episodeNumber", "reason": "not_on_server"}]`, else `[]`. An app may say "3 of 4 episodes; 1 is not on the server". They need no new request: a season's rule brings them when they are there. `unwatched` takes its next episodes and leaves out the missing ones among them. Older apps can ignore it.
  - When `quality` is `"original"` and the device's `profile` plays the source container, video and audio directly, the item becomes `ready` immediately. Otherwise the server prepares an `.mp4` (`-movflags +faststart`) in the background (`state`: `preparing` -> `ready`), keeping subtitle and font URLs alongside it.
  - `versionId`: which file. Send it only when the person **chose** one: `0` is the original, for every scope; a rule keeps the choice for its later episodes. Another number is that kept version, only with one movie or episode. **Left out, the server chooses:** the version kept for this kind of device, if the device plays it as it is and it fits the `quality`, also when it is smaller than the original; else the original. `"quality": "original"` alone is no choice of the original, as older apps send it by default. Asking again without `versionId` takes the choice back.
  - A download asked for before its version was made is the original, and stays so.
- `GET /api/v1/play/downloads`: `{"contract": 1, "rules": [...], "downloads": [...], "withdrawn": [...]}` for this device. A rule has `versionId`: 0 when the person chose the original for it, else null. Each download reports `versionId` (0: the original, or prepared from it), `versionName` (the name of the version, to show; null for the original), `versionChosen` (true: the person chose this file, false: the server did), `state` (`waiting_for_server`, `preparing`, `ready`, `downloaded`, `failed`), `serverState` and `serverProgress` (0..1 while the server fetches from Usenet/torrents), `sizeBytes`, `method`, `container`, `duration`, `tracks`, `chapters`, `marks`, `urls` (`file`, `subtitles`, `fonts`), and `removeFromDevice` (`true` when an `unwatched` smart rule has moved past a watched episode).
  - When preparing fails, the server tries again by itself: 4 tries, with pauses of 5 minutes, 30 minutes and 2 hours. In a pause `state` stays `preparing`, with `attempts` (how many failed), `retryAt` (unix seconds) and `error` (why, a sentence to show). After the last try, or when one try took longer than the server allows (6 times the running time, at most 4 hours), `state` is `failed` with `error`, and stays so: listing does not start it again. A new file of the item does, and so does the person: `POST /play/downloads` for it once more, or
  - Preparing gives way to people who watch: one file at a time, at the lowest priority, and it stands still while what is converted for viewers needs the room in the server's budget. `waitingFor` says so while `state` is `preparing`: `space` (see below), `playback`, `turn` (another download first), or null (worked on, or in a pause after a failed try). Clients ignore values they do not know. A stream is never refused because of a download.
  - Prepared files take at most `streaming.offline_gb` (30 GB; a single larger one is made when nothing else is there) and never leave less free than `storage.min_free_gb`; past that the next ones wait (`waitingFor`: `space`). A prepared file goes when every device that wanted it has confirmed it (`.../complete`) or no longer wants it, and when nobody fetched it for `streaming.offline_days` (7) days: then the next `GET /play/downloads` of the device has it prepared again (`ready` -> `preparing`).
- `POST /api/v1/play/downloads/{id}/retry`: try a download again that failed (or is in a pause) at once, with all its tries. For a download of any device of the person. Answers `{"ok": true}`, also when there was nothing to try again; 404 when the person has no such download.
- `GET /api/v1/play/downloads/devices`: `{"downloads": [...]}` over all devices of the person, for a page that shows them: `id`, `deviceName` (null for a browser), `titleId`, `titleName`, `itemName`, `seasonNumber`, `episodeNumber`, `quality`, `versionName`, `state`, `sizeBytes`, `error`, `waitingFor`, `attempts`, `retryAt`, `updatedAt`. Changes nothing.
- `withdrawn`, in the answers of `GET` and `POST /play/downloads` and of the sync: the downloads of this device that the person may no longer have, or whose title is gone, and why:
  `{"downloadId": 12, "itemId": 123, "titleId": 45, "titleName": null, "reason": "library_taken_away", "removeFromDevice": true}`. They are not in `downloads`.

  | `reason` | What happened | `removeFromDevice` |
  |---|---|---|
  | `library_taken_away` | The person does not see the library any more, or the title moved to one they do not see | true |
  | `age_limit` | The profile's age limit does not allow the title | true |
  | `title_removed` | The title or episode was removed from the server | false |
  | `library_deleted` | The whole library was deleted | false |

  - With `true` the device deletes its file; with `false` it keeps the file, says so, and the person decides. A reason the app does not know: keep the file.
  - A folder that is out of reach, a missing file and a server that does not answer are never in this list. **A download that is in neither list is no reason to delete a file**, nor is an error.
  - `titleName` is null for a title the person may not see. Match by `downloadId`, not by `itemId`: the number of a removed item can be used again.
  - An entry stays until the device confirms it with `DELETE /play/downloads/{downloadId}`. For what was taken away that is not the person's wish to keep it off: when the library comes back, a rule brings the episodes again. Without a `DELETE` the download itself is back.
- `GET /stream/offline/{token}/file`, `/stream/offline/{token}/s/{index}.{vtt|ass|sup}`, `/stream/offline/{token}/fonts/{file}`: uncompressed media transfers. Each use checks that the person is active and may still see the title (401, or 404), and a transfer that runs breaks off within seconds when a library, a profile, a device or an account is taken away. Supporting `Range` / `206 Partial Content` and `ETag` for resumable downloads.
- `POST /api/v1/play/downloads/{id}/complete`: marks the transfer finished (`downloaded`) on the server so just-in-time cleanup and cache pruning may proceed once watched rules are met.
- `DELETE /api/v1/play/downloads/{id}` and `DELETE /api/v1/play/downloads/rules/{id}`: remove a device download or a series rule. An episode removed while a rule still wants it stays away (an `unwatched` rule takes the next one in its place) until it is asked for again: `POST /play/downloads` for the episode, or for the rule once more. Removing what `removeFromDevice` names has no such effect.
- `POST /api/v1/play/offline/sync`: report offline viewing sittings (`plays` with client `eventId`, `itemId`, `startedAt`, `endedAt`, `seconds`, `fromPosition`, `toPosition`, `duration`, `finished`), latest `positions` (`itemId`, `position`, `duration`, `updatedAt`), and manual `watched` toggles (`eventId`, `itemId`, `watched`, `at`). Deduplicated idempotently by `(userId, eventId)`, merged by the time of the act (`at`, `updatedAt`, `endedAt`), not of the sync, so newer server state is never overwritten by stale offline state (a mark "not watched" also leaves a newer resume point), recorded in watch history (`offline: true`), advancing just-in-time lifecycle and smart `unwatched` rules, and returning the updated `rules`, `downloads` and `withdrawn`. What was watched of a download is kept also when its library was taken away meanwhile, or the profile may not see it any more: it is not shown then, and is there again when the library is. So the device syncs **before** it deletes a file or sends the `DELETE`. Other items the person may not see are passed over.

### Admin: **built**

- `GET /api/v1/play/capabilities`: what ffmpeg can do here (version, tested encoders with frames per
  second, filters, the hardware chosen). `POST` tests again.
- `GET /api/v1/play/files/{id}/facts`: what was read from a file. `POST` reads it now (`?packets=true`
  reads every packet when the file has no index).

- Small pictures while seeking (0.2.0-pre.15): `GET /previews`: `{"files", "done", "failed", "bytes", "libraries": [{"libraryId", "on",
  "files", "done", "failed", "bytes"}], "waitsFor"}`, the last one `night`, `playback`, `download`, `space`, or null when nothing waits;
  `PUT /libraries/{id}/previews` with `{"on": false}` removes the library's pictures. `GET /versions` can have `waitsFor` `night` too: the short
  work of the night comes first.
- Conversion profiles and versions (file-rules.md), under `/api/v1`:

| Call | What |
|---|---|
| `GET`, `POST /conversion-profiles`; `PUT`, `DELETE /conversion-profiles/{id}` | The profiles: `{"name", "settings"}` |
| `POST /conversion-profiles/{id}/go-on` | The first five were looked at: make the rest |
| `DELETE /conversion-profiles/{id}/waiting` | Do not make the existing files that wait |
| `GET`, `PUT /libraries/{id}/versions` | `{"profileIds": [1]}`: what new files of the library get |
| `GET`, `PUT /titles/{id}/versions` | The same for a title: `profileIds` null is as the library, `[]` none. `GET` also lists its versions |
| `GET .../versions/estimate?profileId=1` (library or title) | What converting the files there would take. Starts nothing. `POST` to the same address tries short pieces of up to 5 of the files, for better numbers |
| `POST .../versions` with `{"profileId"}` (library or title) | Convert what is there already |
| `GET /conversion-profiles/{id}/estimate?files=older` or `waiting` | The same numbers for the versions made before the profile was changed, or for the files that wait. `POST` tests here too |
| `POST /conversion-profiles/{id}/again` | Make those older versions again. Each stays in use until its new one is ready |
| `GET /versions` | What is made, waits, is ready, was left alone or failed, and `waitsFor` |
| `PUT /versions/paused` with `{"paused"}` | Pause and resume |
| `DELETE /versions/{id}`, `POST /versions/{id}/retry` | Remove one version (never the original), or try or use it again |

  The event stream sends `versions` when something of it changed.
- Rules for unwanted files (file-rules.md), under `/api/v1`:

| Call | What |
|---|---|
| `GET`, `POST /file-rules`; `PUT`, `DELETE /file-rules/{id}` | The rules: `{"name", "condition", "value", "action": "mark" \| "convert" \| "replace", "profileId", "libraryIds", "enabled"}`. A ready-made one cannot be deleted |
| `GET /file-rules/found` | For each rule, also one that is off, the files that are there and fit. Changes nothing |
| `POST /file-rules/{id}/existing` | Start with those files. Only for a rule that is on |
| `GET /file-rules/cases` | The files the rules met, and what became of them. `pack`: the `release` on its way is a season pack, of which only the episodes with a case are taken. `offer`: another release that is right but some minutes shorter, or null: `{"release", "why", "pack", "whole", "episodes", "until"}`. `whole` false: the rest of the pack is fetched when it is taken; `episodes`: for how many files it would be taken. `check`: the new file is here and is read to its end now, or null: `{"progress": 0.42, "speed": 2.1, "secondsLeft": 1500, "onChip": true, "waitsFor": null}`; `speed` and `secondsLeft` null until known; `waitsFor`: `playback` or `download` while it stands still for that. The same in `GET /titles/{id}/file-rules` |
| `POST`, `DELETE /media-files/{id}/keep` | Keep this file whatever the rules say, or apply them again |
| `POST /media-files/{id}/search-another` | Search now; after three downloads, allow three more |
| `POST /media-files/{id}/take-shorter` | Take the `offer`: `{"files"}` says for how many. 400 while another release is on its way, 404 when there is none |
| `GET`, `PUT /titles/{id}/file-rules` | `{"on"}`: whether the rules hold for the title. `GET` also lists its cases |

  The event stream sends `file_rules` when something of it changed. An app needs this only for the admin's pages ([admin.md](admin.md)).

  An estimate has `seconds` and `bytes` with a lower and an upper end (`secondsLow`, `secondsHigh`, `bytesLow`, `bytesHigh`),
  `tested` and `made` (from how many files the numbers come; both 0: a rough guess, not to be shown while a test runs),
  `testing` (`{"done", "of"}`, null when no test runs) and `waitsFor`. A profile has `older`: how many versions were made
  before it was changed. A version has `failedOn`: the devices that could not play it.

- **The search of the night: built** (0.2.0-pre.18; what it may replace: [nightly-search.md](../nightly-search.md)).
  `GET /api/v1/night-search?run=`: `{"enabled", "hour", "run", "nights": [{"id", "startedAt", "finishedAt", "ended", "planned",
  "looked", "found", "notReached"}], "items": [{"itemId", "titleId", "titleName", "kind", "season", "episode", "name", "why", "state", "detail", "release",
  "goodEnough"}], "kept"}`, without `run` the latest. `why`: `missing`, `dub`, `words`, `quality`, `group`, from 0.2.0-pre.23 on also `codec` (the dub is there in AV1) and `reported` (somebody reported the file, and it is to be replaced). `state`: `planned`, `nothing`,
  `skipped`, `not_reached`, `coming`, `here`, `refused`. `ended`: `done`, `time`, `limits`, `indexers`, null while it goes on. `POST` to the same begins one: `{"started"}`, false when one is going on.
  `kept`: the replaced files that can be put back: `{"mediaFileId", "itemId", "titleId", "titleName", "kind", "season", "episode", "name", "release",
  "present", "sizeBytes", "replacedAt", "until", "goodEnough", "newer"}`; `present` is the release of the file there now. `POST
  /api/v1/night-search/put-back` with `{"titleId": 1}`, or also `"itemId"` for one of its items: they go back, and nothing better is looked for. `newer`: the old
  file was put back and this is the other one; only its own `itemId` brings it again, and
  then the search goes on (`undone`):
  `{"putBack", "failed": [{"itemId", "why"}], "undone"}`, 400 with the reason when none did. `PUT` and `DELETE
  /api/v1/items/{id}/good-enough`: nothing better is looked for, or again. The event `night_search` says that it changed.

- **Moving over from Plex, Jellyfin, Sonarr and Radarr: built** (0.2.0-pre.19; the list of what will happen to each file: 0.2.0-pre.20; the Go, which carries it out, and when it is done: 0.2.0-pre.22; [takeover.md](../takeover.md)). Admins only. Apps need nothing of this but
  `handsOff`.

| Call | What |
|---|---|
| `GET /api/v1/takeover` | `{"apps": [{"id", "kind", "name"}], "servers": [{"id", "kind", "name", "people"}], "mediaFolder", "run", "runs"}`: what can be read, the newest import with its `counts`, and the last ten without |
| `POST /takeover/preview` with `{"apps": [1], "servers": [1]}` | Make a preview: `{"run"}`. 400 while one is going on |
| `GET /takeover/{id}` | `{"run": {"id", "state", "sources", "createdAt", "previewedAt", "finishedAt", "step", "error", "counts"}}`. `state`: `previewing`, `previewed`, `importing`, `stopped`, `done`, `failed`. `counts`: `[{"part", "plan", "result", "shown", "lines", "bytes"}]` |
| `GET /takeover/{id}/lines?part=&plan=&failed=&after=&limit=` | `{"lines": [{"id", "part", "plan", "label", "why", "shown", "result", "note", "size", "addedAt"}], "next"}`; `next` goes into `after`, null at the end. `part`: `library`, `title`, `file`, `mark`. `plan`: `take`, `here`, `skip`. `result`: `done`, `skipped`, or null. `shown`: the library, or the person |
| `POST /takeover/{id}/import` | Carry out the newest preview, or go on with it after it was stopped |
| `POST /takeover/{id}/stop` | Stop after the line it is at |
| `GET /takeover-list` | `{"list", "newest", "waits", "outdated"}`: the list of what AlphaReign will do with the files, and the newest one when it is being made or did not get ready. `waits`: something is left alone until its takeover. `outdated`: more was imported since. A list is `{"id", "state", "choices", "createdAt", "finishedAt", "step", "error", "summary"}`; `state`: `making`, `ready`, `failed`. `summary`: `onlyLooking`, `titles`, `files`, `counts`, `fetchedBytes`, `betterBytes`, `search`, `warnings`, `rules` |
| `POST /takeover-list` with `{"choices": {"names": "ours"}}` | Make a new list: `{"newest"}`. The keys are those of `rules`, the values `ours` or `theirs`; what is left out is as it is beforehand. 400 while one is being made. Nothing else is started |
| `POST /takeover-list/{id}/stop` | Stop making it |
| `GET /takeover-list/{id}/titles?what=&after=&limit=` | `{"titles": [{"titleId", "title", "library", "counts", "place", "now"}], "next"}`. `now`: `waits`, `undone` (it needs a new list) or `over`. `what`: `stays`, `renamed`, `moved`, `converted`, `better`, `fetched`, `deleted` |
| `GET /takeover-list/{id}/titles/{titleId}?what=` | `{"files": [{"id", "mediaFileId", "label", "what", "rule", "why", "path", "becomes", "bytes"}]}` |
| `GET /takeover-list/{id}/titles/{titleId}/beside` | `{"beside": [{"path", "becomes", "bytes"}]}`: what lies beside its files. `becomes` is null for what stays |
| `GET /takeover-go` | `{"goes", "waiting": [{"id", "name", "titles"}]}`: every Go, newest first, and how many titles wait, by library. A Go is `{"id", "listId", "onlyFor", "state", "step", "why", "createdAt", "finishedAt", "titles", "renamed"}`; `state`: `going`, `paused`, `stopped`, `done`. `titles` counts by state: `waits`, `moving`, `moved`, `free`, `done`, `held`, `backing`, `undoing`, `undone`, `left` |
| `GET /takeover-go/check?listId=&libraryId=&titleId=` | `{"ahead": {"titles", "deleted", "deletedBytes", "held"}, "apps"}`: what a Go for these would take and delete, and the old apps in the way, asked now: `[{"sourceId", "name", "kind", "answers", "titles", "some"}]` |
| `GET /takeover-go/players` | `{"players": [{"id", "kind", "name", "error", "folders": [{"library", "folder", "theirs", "reads", "fits"}]}]}`: the folders Plex and Jellyfin must have |
| `POST /takeover-go` with `{"listId": 1, "libraryId": 2, "titleId": 3, "off": [1]}` | Carry out the newest list, for a library, a title, or without both for everything. `off`: apps that do not answer and are switched off, as the person says. `{"outcome": "begun", "id"}` or `{"outcome": "refused", "apps"}`. 400 when the list or its rules are old, or one is going on |
| `GET /takeover-go/{id}/titles?state=&after=&limit=` | `{"titles": [{"id", "titleId", "title", "state", "why", "canUndo"}], "next"}` |
| `POST /takeover-go/{id}/pause`, `/stop` | After the title it is at: `{"go"}` |
| `POST /takeover-go/{id}/resume` with `{"off": [1]}` | Go on. Answers as `POST /takeover-go` |
| `POST /takeover-go/{id}/undo` with `{"titleId": 3}`, or `{}` for all | Give the old names back: `{"titles"}`, how many |
| `GET /takeover-done` | `{"state", "since", "left", "stays", "waitsForRoom", "apps", "players", "report", "told"}`. `state`: `none`, `almost`, `done`. `left`: `[{"kind", "many", "what", "todo", "some", "mayStay"}]`. `report`: `files` with `planned` and `done` for each `what` |
| `POST /takeover-done/may-stay` | What could not come in may stay as it is. Answers as `GET /takeover-done` |

  `GET /titles/{id}` has `handsOff`: `title` when all of it came with the import and is left alone, `files` when only some of its files did, else null.
  What would change such a title or file is answered with 400 and the reason. People can be told of `takeover_done`, as of the other events.

## Media: `/stream/{token}/...` **built**

The token is random (128 bits), belongs to one session, and stops working when the session ends.
It is in the path because AVPlayer, Roku, Cast receivers and TV players cannot be relied on to send
cookies or headers. These responses are never compressed and never logged as slow.

| URL | What |
|---|---|
| `/stream/{t}/file` | The original file with byte ranges (direct play) |
| `/stream/{t}/master.m3u8` | Master playlist: one video variant and every audio track as a rendition |
| `/stream/{t}/v/index.m3u8` | Video playlist |
| `/stream/{t}/v/init.mp4`, `/stream/{t}/v/{n}.m4s` | Video init segment and segment `n` |
| `/stream/{t}/a/{track}/index.m3u8`, `.../init.mp4`, `.../{n}.m4s` | One audio track. Every init segment and segment, picture or sound, holds exactly one track, and all answer `Range` |
| `/stream/{t}/s/{track}.vtt`, `.ass`, `.sup` | Whole subtitle file for clients that draw it |
| `/stream/{t}/s/{track}/index.m3u8` (and `{track}.hls.vtt`) | WebVTT rendition in the master playlist, for players that show only HLS subtitles |
| `/stream/{t}/fonts/{file}` | Font attachment extracted from an MKV container, for client ASS subtitle renderers |
| `/stream/{t}/previews/{n}.jpg`, `/stream/{t}/previews/index.m3u8` | Pictures while seeking: a sheet, and the I-frame playlist (0.2.0-pre.15) |

The master playlist names its tracks for players that choose by it: every name in a group is
different (title or language, then channels and codec, then a number), `LANGUAGE` is a BCP 47 tag
(`en`, `pt-BR`), every sound track has `AUTOSELECT=YES` and the chosen one `DEFAULT=YES`. Atmos in
E-AC-3 is `CHANNELS="16/JOC"` for a client that plays it. Dolby Vision 5 has `CODECS="dvh1.05.xx"`; 8 has its
base layer in `CODECS` and `SUPPLEMENTAL-CODECS="dvh1.08.xx/db1p"` (`db4h` over HLG).

Playlists are complete VOD playlists from the first request (`#EXT-X-PLAYLIST-TYPE:VOD`,
`#EXT-X-ENDLIST`), version 7, fMP4 segments, so every player can seek anywhere at once.

- **Segments.** A remux cuts on the file's own keyframes, read from its index (Matroska Cues, MP4
  sample tables), grouped to at least 3 s. A transcode cuts on a fixed grid (an opening ramp of `[1, 1, 1, 1, 2, 2, 2]` s for instant start, then
  3 s) with keyframes forced on it. Segment `n` always covers the same time, whichever ffmpeg run made it: this is
  checked by a test that compares a seek's segments with a run from the start.
- **Audio** is its own rendition on the same boundaries; switching tracks never touches the video.
- **Timestamps** are the file's own, moved 10 s forward (no time may be below zero, which browsers
  misread). Players place segments by the playlist, so the shift is not seen.
- **Asking for segment `n`:** made already: sent at once. Up to 4 segments past the running ffmpeg:
  waits for it, woken the moment the segment is complete (up to 30 s). Anything else is a seek: a new
  ffmpeg starts at that segment's keyframe; what was made stays.
- **Throttling:** the server prepares up to "Prepare ahead of the viewer" (120 s by default) past the
  last segment asked for, then stops reading ffmpeg, which then waits without using the processor.

## What a client must do

1. Build the capability profile from what the platform says it decodes, not from a fixed list.
2. Start, play `urls.file` or `urls.hls`, report progress every 10 s, end the session when done.
3. Offer the audio tracks of the master playlist, and the subtitles in `tracks`.
4. Show the method and reasons in an info view.
