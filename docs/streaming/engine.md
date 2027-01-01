# The engine, its interface, and sharing one machine

## The crate `ar-stream` (built)

| Module | What |
|---|---|
| `tools` | Finds ffmpeg and ffprobe: the Streaming setting, else beside the program, else the system's |
| `caps` | Tests ffmpeg at start: version, a one-second real encode per encoder, filters; picks the hardware |
| `facts` | Every stream of a file (codec, profile, level, size, bit depth, frame rate, colour, HDR and Dolby Vision, channels, language, flags) and its chapters, from ffprobe; stored in `media_facts` |
| `keyframes` | The keyframe index from the file's own Matroska Cues or MP4 sample tables (milliseconds, a few kilobytes read); from packets when there is none |
| `plan` | The decision per stream, the segment grid, the HLS playlists |
| `fmp4` | Splits ffmpeg's fragmented MP4 into the init segment and timed fragments |
| `session` | Sessions and renditions: runs ffmpeg, groups fragments into our segments, waits, throttles, seeks |

`ar-server` has thin routes (`stream_routes.rs`); the media routes sit outside compression.

## How a remux run works (built)

1. ffmpeg copies one stream (`-c copy`, or converts audio to AAC) from the segment's keyframe on
   (`-ss`), keeping the file's timestamps (`-copyts`, shifted 10 s forward with `-output_ts_offset` so
   none is below zero), and writes fragmented MP4 with one fragment per keyframe to its stdout.
2. We read the pipe, split it into the init segment and fragments, read each fragment's time from its
   `tfdt`, and put it in the segment the grid says. ffmpeg never decides a cut.
3. A finished segment is written to the session's folder and every request waiting for it is woken.
4. Once the run is "Prepare ahead" (120 s) past the last request, we stop reading. ffmpeg blocks on
   the full pipe and uses no processor until the viewer comes nearer. No signals, no timers.
5. A request far from the running ffmpeg starts a new run there; the old run stops when it sees a newer
   run number. What was made stays.

A test (`crates/ar-stream/tests/real_ffmpeg.rs`) makes a file with B-frames and irregular keyframes,
remuxes it from the start and from a seek, and checks that the segments after the seek hold the same
frames as the full run and start exactly on their keyframes; and that the Rust index readers give the
same keyframes as ffprobe's packet scan for MKV, MP4 with the index at the front, and at the end.

## The engine interface (phase 2, around what is built)

Everything outside the engine speaks in our own terms: a job description in, segments out. Nothing
outside the engine builds an ffmpeg argument. A Rust engine can then take over one kind of job at a
time.

```rust
pub trait Engine: Send + Sync {
    /// What this engine can do on this machine: decoders, encoders, hardware, filters.
    /// Found by a short real test at start-up, not by reading `-encoders`.
    fn capabilities(&self) -> &Capabilities;

    /// Facts about a file: every stream, and the keyframe index.
    async fn probe(&self, file: &Path) -> Result<MediaFacts>;

    /// Start producing segments `job.first ..` of one rendition.
    async fn start(&self, job: JobSpec) -> Result<Box<dyn Job>>;
}

pub struct JobSpec {
    pub input: PathBuf,
    pub rendition: Rendition,          // Video { copy | encode {codec, size, bitrate, tone_map, burn_in} }
                                       // Audio { track, copy | encode {codec, channels, bitrate} }
                                       // Subtitle { track, to: WebVtt }
    pub grid: SegmentGrid,             // exact segment boundaries on the source timeline
    pub first: u32,                    // first segment to produce (a seek starts here)
    pub out_dir: PathBuf,
    pub hardware: HardwarePlan,        // which device, or none
    pub priority: Priority,
}

pub trait Job: Send {
    /// Each finished segment, the moment it is complete: number, path, duration, bytes.
    fn segments(&mut self) -> &mut Receiver<SegmentDone>;
    fn pause(&self);                   // throttling
    fn resume(&self);
    async fn stop(self: Box<Self>);
    fn stats(&self) -> JobStats;       // speed, CPU, frames, errors
}
```

Engines planned:

| Engine | Jobs | When |
|---|---|---|
| `FfmpegEngine` | everything | 0.2.0 |
| `RustRemux` | video copy and audio copy into fMP4, straight from the source file by byte ranges, no process | right after 0.2.0, the first piece of the Rust engine |
| `RustEngine` | decode, filter, encode with hardware APIs | long term |

The remux path is the best first piece for Rust: no decoding, a seek costs nothing (each segment is cut
from the index), and it is the path most plays will take.

## ffmpeg as engine 1

- One ffmpeg process per run, started with `tokio::process`, killed when dropped.
- Segments are cut by us from ffmpeg's fragmented MP4 on a pipe (above); the playlist the client sees
  is ours, never ffmpeg's.
- Transcode (built): keyframes are forced on the grid (`-force_key_frames` filtered to future segment boundaries for software and VideoToolbox, a fixed
  GOP for Quick Sync and NVENC), and a seek starts ffmpeg at the exact grid time with output timestamps
  offset to the source timeline, so segment `n` is the same whichever run made it. Jellyfin's seek
  stalls come from not doing this (`smoother.md`).
- Opening ramp (`[1, 1, 1, 1, 2, 2, 2]` s, then 3 s) where the grid allows; measured 260 ms to first frame against 530 to 740 ms for 4 s.
- Pause and resume: by not reading ffmpeg's output (built). Works the same on every system.
- Hardware: tested at start-up with a one-second encode per path (VideoToolbox, Quick Sync, VAAPI,
  NVENC). A path that fails the test is not offered. A job whose hardware fails mid-way is
  restarted in software at the same segment without the viewer seeing more than a short wait.
- The start-up test converts two half-second films (HDR10 and HLG, in `crates/ar-stream/assets`) with
  each way this machine has, and looks at the picture. A way that leaves the colours as they were does
  not count as working: Quick Sync on a Celeron J4125 reports no error and changes nothing. Each way
  that gets the colours right then converts three seconds of 4K to 1080p, and must do it at 1.5 times
  the speed it plays, or it is not used: on that Celeron the tone curve on the processor ran at 0.2.
  The log has both ("HDR to SDR tested"). The order
  is the chosen hardware, the same Intel chip through VA-API, then decoding on the GPU with the tone
  curve on the processor. Dolby Vision without a base layer (profile 5) always takes the last one. HDR10
  without light data is tested by itself (`hdr10-plain`), as some tone mappers refuse it. When no
  right way is fast enough, HDR10 and HLG are converted without a tone curve and look pale, and
  Dolby Vision 5 does not start: `not_playable` with a sentence that says why. HLG on an Intel chip that
  has no way for it gets one more: only its colours are made stronger (`colours` in `toneMaps`). The test
  looks for the brightness, contrast and strength whose picture of 16 grey steps and 7 colours is nearest to
  the right one, and uses it when the steps are within 12 and the colours within 10 on average
  (`measurements.md`, section 18). Where that fails too, the first person sees HLG pale, and a version in SDR
  is made ahead while nobody watches (setting `streaming.sdr_versions`). The results are in
  `GET /play/capabilities` under `toneMaps`.
- Tone mapping: hardware where tested good (VideoToolbox measured 13x at 0.3 cores for 4K to 1080p),
  else software, else (weak CPU, no working hardware) the decision offers the HDR original to clients
  that can show it, and a clear "this needs a stronger server" otherwise.

### Which ffmpeg

Decided: the Docker image carries jellyfin-ffmpeg (GPL-3, with Quick Sync, VAAPI, NVENC, libass, zimg
and libplacebo), and the example Docker file passes the graphics device. The plain programs use the
ffmpeg set in Settings, else one beside the program, else the system's (built), and the Health page
says what it lacks (built). Our own build later. A build with x264 and x265 is GPL, which fits
AlphaReign's GPL-3. The Docker change is phase 3.

## Several streams on one machine

- **Budget.** At start-up the server measures how much it can transcode (a few seconds of 1080p per
  path) and keeps a budget in "1080p real-time units". On the Mac: about 12 units, CPU or VideoToolbox
  (`measurements.md`). A job costs its expected units (1080p transcode 1, 4K to 1080p 2 to 3, remux
  about 0.02, audio only about 0.01). Admin can override.
- **Admission.** A new session is admitted at its best quality if the budget allows; else at a cheaper
  plan (remux instead of transcode where the client can take it, lower resolution, hardware instead
  of software); else refused with "server busy" and what is running. Never admitted to stall.
- **Throttling** is always on and runs on the real play position from the progress reports and segment
  requests, not on timers: a job runs until it is 120 s ahead of the viewer, pauses, and resumes at 60 s
  ahead (settings). Built for remux by not reading the pipe. Remuxes are throttled the same way, so a 1000x remux does not fill the disk.
  Once every viewer is buffered, each job needs only 1x, so the budget is what limits real viewers.
- **Priority.** A segment someone is waiting for beats read-ahead, read-ahead beats pre-warm, and all of
  them beat background work (conversion, keyframe indexing, probing). ffmpeg for playback runs at
  normal priority; conversion jobs drop to the background priority that `ar-work` already uses.
- **Downloads.** On a NAS that downloads and streams at once, unpacking and disk writes compete with
  segment reads. Playback reads come first; on a server the budget calls weak, unpacking waits while someone watches; downloads go on.
- **Limits** per user (streams at once, max quality, transcode allowed) and per server (max transcodes),
  default "automatic" from the measured budget; an admin can set numbers.

## Segment cache

- Folder: `<data>/cache/stream/` by default (`r/`, `subs/`, `fonts/`), 10 GB (`streaming.cache_gb`), both settings (**built**: shared by `(file, mtime, grid, rendition)` across concurrent viewers, with multi-viewer prune protection and LRU eviction).
- Keyed by file, plan (codec, size, bitrate, tone map, burned subtitle) and segment number, so two
  viewers of the same file and plan share segments, and seeking back is free.
- Size cap (default 10 GB), least recently used out first; segments of a live session are kept
  near the viewer. Cleared on start-up of a new version.
- Measured sizes: 1080p at 8 Mb/s is 3.6 GB per hour; a remux of a 4K film costs its own size.
  A remux cache is therefore kept only around the play position (5 minutes behind, read-ahead in front).

## When playing fails (built, 0.2.0-pre.14)

`recovery.rs`. A session remembers what was tried in its play. A start with `previous` ends the failed session and takes the next way: for the
same file as it is, repackaged (also the other way round, when a second player of the device can take the file itself), converted, converted on the processor; between them the item's finished versions and its other files; after
`stalled` what the next section says. A way that cannot even begin counts as tried. When none is left the answer is one sentence. After a minute
of playing, the way that played is kept for this device and this file (`way_that_played`), with the size and date of the file, the app's
version and the server's; when one of them is another, it is forgotten. The log has one line for each failure, `play failed`, with
what was taken instead; of a repackaged original also its picture, and the level it was sent with.

## When a play stalls (built, 0.2.0-pre.19)

`line.rs` measures, `recovery.rs` decides. The rules are in [api.md](api.md), "When it stalls" and "A larger picture again".

- **The line:** a body is asked for its next part when the connection took the last one. That time, against the bytes, is what the line carries.
  Picture and sound at once count as one. Judged over the last 45 seconds, and only with at least 5 seconds of waiting in them.
- **The server:** how long a request waited for a piece, apart for a converted picture and for everything else (repackaging, sound, disk).
- **The player:** when 6 seconds or more beyond the viewer's place had gone out (less 4 MB, which may still lie in buffers), neither was the limit.
  For a file played as it is, pieces say nothing: a player that takes a lot at once and then nothing holds back by itself.
- **Room for more:** what the player says (`lineBits`), else bursts of 12 MB. The time the server needed counts against the line here, so
  the number is never too high.
- **What it cannot see:** a proxy or large buffers on the way that take everything at once and pass it on slowly. Small pictures vanish in them even on a
  plain line. The player's own `lineBits` shows such a line. Without it the limit is "not seen", and the picture becomes
  smaller only after the same way and the full size stalled as well. After a new start of the server nothing is measured, and the same holds.
- The log line `play failed` names the limit: `stalled: file 12 repackaged kept stopping (...); the limit was the line, which carried 24.0 of
  50.0 Mbit/s; taken instead: ...`. A step up is the line `play goes on larger`.

## The level of a copied picture

`level.rs`. Some files name a far higher level than their picture needs, such as 6.2 for 1080p at 1.5 Mb/s. Apple's rules for HLS take HEVC up
to 5.1 and H.264 up to 5.2. When a picture is copied and its level is higher than size, frame rate and bits need, the playlist and the
stream's own headers say the lower one (`hevc_metadata`, `h264_metadata`). It is never raised, the picture stays as it is, and so does the file.
How many pictures a stream keeps is not among the stored facts, so there is room for 16, the most there can be: 1080p HEVC gets 5.0 or more.

## Openings and credits (built, 0.2.0-pre.14)

`skips.rs` and `alike.rs`. For each kind of mark the surest source that has it: the names of the chapters, the sound, a service.

- **Sound.** At night, from 1:00 to 5:59 (`streaming.night_from_hour`, `streaming.night_to_hour`: the first and the last hour), while nobody watches and nothing is prepared, one
  episode at a time: ffmpeg on one thread at the lowest priority reads the first 10 and the last 6 minutes (at most 40 % of the episode each) as
  5.5 kHz mono, and stands still when somebody begins to watch. That becomes 8 numbers of 32 bits a second. The longest stretch that is the
  same in the four nearest episodes, and at least 15 s long, is the opening (at most 200 s) or the credits. The numbers of the last three
  episodes of a season stay in the cache, so a new one next week needs only itself. Off with `streaming.skip_by_sound`.
- **What it costs.** On the development Mac 130 ms for the numbers of 20 minutes and 20 ms for a comparison, beside ffmpeg. The brake
  is the disk: ffmpeg reads those 16 minutes with the picture, about 1 GB for an episode of 8 Mb/s. **Not yet measured on the NAS**, and not
  tried with real episodes, only with made ones.
- **A service** (TheIntroDB, `streaming.skip_service`, off by itself). Asked only for what neither chapters nor sound say, one question every
  3 seconds, and again after a month when it knew nothing. It learns the TMDB number, season, episode and length, and the address
  of the connection. Switched off again, its answers are not used.
- A file that changed is looked at anew.

## Small pictures while seeking (built, 0.2.0-pre.15)

`previews.rs`, `picked.rs` and `alone.rs`. One picture every 10 seconds, 320 wide, kept in `<data>/previews` as one small H.264 film for each file in
which every picture is a keyframe. The I-frame playlist points into it by byte range; the sheets (10 by 10 pictures) are made of it when one is
asked for, all at once, and removed after two days without use.

- **Where they come from**, the first that works: a `.bif` file beside the film (`<film>.bif`, `<film>-320-10.bif`), a `<film>.trickplay` folder, single
  keyframes from the places the film's own index names (MKV, MP4), or the whole file when it has no index (TS, AVI), up to 4 GB. Pictures of
  another program are used only when their times fit the length of the film and they are at most 15 s apart.
- **Single keyframes** go to one ffmpeg as a small Matroska stream. A keyframe of H.264 in an open group (most Blu-rays) counts its place from an
  earlier one: a decoder that sees only keyframes mixes up their order, as ffmpeg's own `-skip_frame nokey` does. Such a picture gets the head of
  an IDR picture; in HEVC a CRA picture is named BLA. Films coded in fields (some 1080i discs) are not rewritten, and may stay without pictures.
- HDR becomes SDR on the processor, after the picture was made small. Dolby Vision 5 needs `tonemapx` for right colours, as everywhere.
- A file that changed gets new ones, one that is gone loses them. One that failed is not tried again until it changes; one on a disk that is off
  is tried the next night. A library can be switched off; a kept version shows the pictures of its original.
- **What it costs:** `measurements.md`. **Not yet measured on the NAS**, not tried with the Apple player, only with made films.

## The order of quiet work (built, 0.2.0-pre.15)

One thing at a time, so that openings, pictures and versions do not take the disk from each other:

1. **Somebody watches:** everything else stands still, at once, also ffmpeg in the middle of a file.
2. **A download is prepared for a device:** the rest waits.
3. **At night** (`streaming.night_from_hour` to `streaming.night_to_hour`, 1:00 to 5:59): an episode is listened to for its opening, then a film gets
   its pictures, in turn, one file at a time. A kept version that is being made stands still meanwhile and goes on where it was.
4. **Kept versions** at every other hour, and at night as soon as neither openings nor pictures are left.

Pictures are made in this order: what somebody is in the middle of and what came in the last 14 days, the newest first; then what was not watched yet
of the titles played most in the last 90 days; then the rest, the newest first. So the first morning shows them for what is most likely watched.

## Reading a film to its end (built, 0.2.0-pre.16)

`reading.rs`. A new file is read to its end before it takes the place of another, and every version after it was made. The whole film is decoded:
damage in a film is often one place of a few kilobytes, and a check of the beginning, the end and some places between would pass over it nearly
every time. The old file goes after this check, so it is worth the time; what changed is who does it and what a stop costs.

- **The graphics chip decodes** where a working one is set. What it complains about, only that piece of 5 minutes, the processor reads
  again, and the processor has the last word. Before 0.2.0-pre.16 one complaint sent the whole film to the processor. After two pieces that only the chip
  complained about, the processor reads the rest. The log says "the graphics chip complained about a piece".
- H.264 up to 1080p goes to the processor (not on a Mac): it notices broken pictures itself and is about as quick there. H.264 with 10 bits always does, as no
  chip here reads it.
- **In pieces of 5 minutes**, each 10 seconds into the next. How far it is, is kept with the case (`file_case.proving`) or with the half-made
  version, with the size and date of the file. After a stop it goes on by itself at the last whole piece. A complaint about the first pictures of a piece
  that belong to the one before is told apart by reading once more from 30 seconds earlier.
- The card "Unwanted files" shows how far it is, the time left, chip or processor, and when it waits for somebody who watches.

## A version is made in pieces (built, 0.2.0-pre.16)

`pieces.rs`. Before, a stop of the server threw away everything of a version that was being made. Now the picture is made in pieces of 5 minutes or a little more, each cut just before a
keyframe of the original, and at the end joined with the sound and the texts, which are made in one go. A stop costs the piece that was being made.

- The pieces and `.plan.json` are in `.making-<id>` beside the version. They count only while the original, the settings of the profile, ffmpeg's version
  and the chip are the same; else it begins anew. What belongs to no waiting version any more is removed at the start of the server.
- The film is made in one go, as before, when it has no index or no steady rate, when there is not room for it twice, or when the pieces do not fit
  together (another head, another number of pictures).
- When the server is told to stop, ffmpeg is told so too; that is not counted as a failure of the version.
- Conversions for a device's download are not made in pieces: a stop begins them anew.

## A program that did not end by itself (built, 0.2.0-pre.23)

Only what ffmpeg, ffprobe or an unpacker says itself tells something about a file. When one is ended by a signal from outside (a system without memory,
a service manager that stops the whole group), nothing is written down, deleted or left out for it, and the work is done again: an import (see
[the nightly search](../nightly-search.md)), a version, the conversion of a library, the pictures for seeking, openings and credits, the unpacking of
a download. After three times it counts as failed, so that a file that takes all memory is not begun for ever. A crash may come from the file: the
same is tried once or twice more, or another way is, before it counts. While the server stops, a job that fails was no try.

## Pre-warm

When a title page opens with a Play button for a file not yet in the cache, the server may decide the
plan and produce the first segment at the resume point ahead of time (cost: under 0.1 s of work for a
remux, about 0.3 s for a transcode). Skipped when the server is busy. To be measured before it is kept.
