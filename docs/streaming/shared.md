# Using the streaming engine from other jobs, and merging it early

The conversion profiles and the quality check of files of unknown quality are built on the same
parts as playback. This file says what they can call, and how the parts can reach `main` before the
whole of 0.2.0.

## What a convert job can call (crate `ar-stream`)

| Need | Call |
|---|---|
| What is in a file | `Streaming::read_facts(media_file_id, false)` reads and stores; `facts::load(&db, id)` gives what is stored: `MediaFacts` with every stream (codec, profile, level, size, bit depth, frame rate, colour, `hdr`, Dolby Vision profile and compatibility, channels, `atmos`, language, flags) and the chapters |
| Its quality in short | `MediaFacts::quality()`: resolution class (a 1920x800 film is 1080), size, video codec, bit depth, HDR, bitrate, best audio, Atmos |
| What a device plays | `plan::devices::{apple_tv_4k, most_support, browser}`, or a `plan::Profile` made from a conversion profile |
| Whether and why to convert | `plan::decide(&facts, &profile, &Choice { max_height, .. })`: `method` Direct means nothing to change; `reasons` say what does not fit; `video`, `audio`, `subtitle` say what to do with each |
| The audio track to put first | `plan::pick_audio(&facts, &profile)`: an Atmos track the device plays as Atmos first |
| The hardware to use | `Streaming::hardware_for(VideoCodec::Hevc)` (tested at start), `Streaming::software_tone_map()`, `Streaming::capabilities()` |
| The ffmpeg command | `command::args(&Job { input, start: None, maps, output: Output::File { path, container } })`: one `Map::Video` (copy, or `Encode` with `quality: Some(crf)`, `slow: true`, `tone_map`, `ten_bit`, `max_height`), one `Map::Audio` per track to keep (copy or encode), `Map::Subtitle` (copy, or `mov_text` for MP4), `Map::Attachments` (fonts, MKV). The program is `tools::ffmpeg(&settings)` |

The faults listed in the conversion todo are avoided by these parts: 10-bit and HDR are never
squeezed into 8-bit without tone mapping (`ten_bit`, `tone_map`); each audio track has its own map,
so surround is never replaced by stereo; fonts are mapped; picture subtitles stay in MKV.

Not there yet, for the convert job to add or ask for: a `default` mark per audio map (to make the
Atmos track the default), and copying the original's metadata (titles, languages) explicitly.

## Files of unknown quality

The `read_media_facts` job reads every media file in the background: every ten minutes, 50 files at
a time, newest first, and again when a file's size changes. It reads the streams with ffprobe (about
50 ms a file) and the keyframes from the file's own index (milliseconds); only files without an
index (TS, AVI) are read whole. The result is in `media_facts`. The release agent's quality check
calls `facts::load(&db, id)` and `MediaFacts::quality()`; no second reader is needed.

## Apple TV and Atmos

- A track's `atmos` comes from ffprobe's profile ("Dolby Digital Plus + Dolby Atmos", "Dolby TrueHD +
  Dolby Atmos").
- `devices::apple_tv_4k()` says Atmos only through E-AC-3. With no track asked for, playback picks the
  E-AC-3 Atmos track and copies it (`audio.atmos: true`).
- A TrueHD Atmos track is never promised as Atmos there: it is converted to E-AC-3 5.1 (ffmpeg writes
  no Atmos), `audio.atmos` is false, and the track is named "(without Atmos)" in the playlist.
- Tests: `plan::tests::apple_tv_gets_the_e_ac_3_atmos_track_and_never_atmos_from_truehd`.

## Merging to main before 0.2.0

The branch can merge as it is at any commit whose tests pass; nothing in it changes what main does
today unless it is switched on:

- Migration 0048: `media_facts`, `play_position`, `user_library`, `user.all_libraries` (default 1:
  every user sees every library, as now), `user.remote_max_mbps`. The number is renumbered above
  main's newest at each merge.
- `streaming.enabled` should default to off on main until 0.2.0 (one line in `settings.rs`); the play
  routes then refuse, and the Play buttons are hidden when it is off (to be added before the merge).
- The facts job runs either way. On a large library its first pass reads every file's streams
  once (about 50 ms each, 50 files per ten minutes); that is the part the quality check needs.
- The Docker image with jellyfin-ffmpeg and the graphics device in the example compose file are
  independent of the switch; they also give the convert job hardware encoders.

Suggested: the release agent merges `streaming` after the next run here has added the off switch and
the hidden Play buttons; the commit to merge will be named in the report to iris.
