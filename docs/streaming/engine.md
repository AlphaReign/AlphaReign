# The transcoder, its interface, and sharing one machine

## A new crate: `ar-stream`

Owns sessions, the job manager, the segment cache and the engines. `ar-server` gets thin routes for
`/api/v1/play` and `/stream`. File facts (streams, keyframe index) are read by `ar-import` after a scan
or import and stored with the media file.

## The engine interface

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
| `RustRemux` | video copy and audio copy into fMP4, straight from the source file by byte ranges, no process | after 0.2.0, first piece of the Rust engine **[Q12]** |
| `RustEngine` | decode, filter, encode with hardware APIs | long term |

The remux path is the best first piece for Rust: no decoding, a seek costs nothing (each segment is cut
from the index), and it is the path most plays will take.

## ffmpeg as engine 1

- One ffmpeg process per job, started with `tokio::process`, killed on drop (as `ar-import` already does).
- Segments are learned the moment ffmpeg closes them: ffmpeg's segment muxer can write each finished
  segment's name to a pipe we read (`-segment_list pipe:1`), not by polling the folder. The playlist the
  client sees is ours, never ffmpeg's. (To be proven in phase 2: fMP4 output through the segment muxer.)
- Exact cuts: keyframes are forced on the grid (`-force_key_frames` for software and VideoToolbox, a fixed
  GOP for Quick Sync and NVENC), and a seek starts ffmpeg at the exact grid time with output timestamps
  offset to the source timeline, so segment `n` is the same whichever run made it. Jellyfin's seek
  stalls come from not doing this (`smoother.md`).
- First segment short (1 s) where the grid allows; measured 260 ms against 530 to 740 ms for 4 s.
- Pause and resume: SIGSTOP and SIGCONT on Linux and macOS; the job object or `NtSuspendProcess` on
  Windows. Not keys on stdin, which needs a patched ffmpeg.
- Hardware: tested at start-up with a one-second encode per path (VideoToolbox, Quick Sync, VAAPI,
  NVENC, AMF). A path that fails the test is not offered. A job whose hardware fails mid-way is
  restarted in software at the same segment without the viewer seeing more than a short wait.
- Tone mapping: hardware where tested good (VideoToolbox measured 13x at 0.3 cores for 4K to 1080p),
  else software, else (weak CPU, no working hardware) the decision offers the HDR original to clients
  that can show it, and a clear "this needs a stronger server" otherwise.

### Which ffmpeg **[Q3]**

The ffmpeg on the Mac lacks libass and zimg; the Debian ffmpeg in the Docker image lacks the Intel
media driver for Quick Sync. Recommended: the Docker image carries a known full build (jellyfin-ffmpeg is
GPL-3 and packaged for Debian, with Quick Sync, VAAPI, NVENC, libass, zimg and libplacebo), and the plain
programs look for ffmpeg next to themselves, then on PATH, and report in Health what is missing. Our own
build later. Note: a build with x264 and x265 is GPL, which fits AlphaReign's GPL-3.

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
  ahead (settings). Remuxes are throttled the same way, so a 1000x remux does not fill the disk.
  Once every viewer is buffered, each job needs only 1x, so the budget is what limits real viewers.
- **Priority.** A segment someone is waiting for beats read-ahead, read-ahead beats pre-warm, and all of
  them beat background work (conversion, keyframe indexing, probing). ffmpeg for playback runs at
  normal priority; conversion jobs drop to the background priority that `ar-work` already uses.
- **Downloads.** On a NAS that downloads and streams at once, unpacking and disk writes compete with
  segment reads. Playback reads come first; a setting can pause unpacking while someone is watching
  **[Q7]**.
- **Limits** per user (streams at once, max quality, transcode allowed) and per server (max transcodes),
  default "automatic" **[Q7]**.

## Segment cache

- Folder: `<data>/cache/stream/<file>-<plan>/` (a separate folder can be set, e.g. an SSD) **[Q9]**.
- Keyed by file, plan (codec, size, bitrate, tone map, burned subtitle) and segment number, so two
  viewers of the same file and plan share segments, and seeking back is free.
- Size cap (default 10 GB), least recently used out first; segments of a live session are kept
  near the viewer. Cleared on start-up of a new version.
- Measured sizes: 1080p at 8 Mb/s is 3.6 GB per hour; a remux of a 4K film costs its own size.
  A remux cache is therefore kept only around the play position (5 minutes behind, read-ahead in front).

## Pre-warm

When a title page opens with a Play button for a file not yet in the cache, the server may decide the
plan and produce the first segment at the resume point ahead of time (cost: under 0.1 s of work for a
remux, about 0.3 s for a transcode). Skipped when the server is busy. To be measured before it is kept.
