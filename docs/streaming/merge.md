# Merging `streaming` into main early, with watching switched off

A step for iris to approve and the release agent to carry out. Nothing here is merged by the
streaming agent. Afterwards the release agent swaps its own ffprobe reader for the facts reader and
builds conversion profiles on the engine (`shared.md`).

## What main gets

| Part | What | With the switch off |
|---|---|---|
| Migration 0052 (renumbered above main's newest at the merge) | Tables `media_facts`, `play_position`, `user_library`; columns `user.all_libraries` (default 1) and `user.remote_max_mbps` (default empty) | Tables fill only with facts (below); every user still sees every library |
| Crate `ar-stream` | Facts, keyframe index, decision, command builder, sessions, cache | Linked in, idle |
| Job `read_media_facts` | Every 10 minutes, 50 files a time, newest first: ffprobe (about 50 ms a file) and the keyframe index from the file's own index (milliseconds). A file without one (TS, AVI) is read whole | **Runs.** It is what the quality check needs |
| Routes `/api/v1/play/...` | Start, progress, end, positions, continue, next up, capabilities, file facts | Start answers 403 `streaming_off`; the admin routes answer |
| Routes `/stream/{token}/...` | Playlists, segments, subtitles, the file | No session can start, so no token exists |
| Settings group "Streaming" | Ten settings, six of them under "Show advanced" (new in this run: `idle_ahead_seconds`, how far ahead a conversion prepares while the machine has room) | Shown in Settings, Streaming; "Watch in AlphaReign" is off |
| Per-library access | Users screen: libraries a user sees, limit outside the home | Enforced, but every user starts with all libraries |
| `/auth/me` | Also says whether watching is on | Play buttons and the watch-first home stay hidden |
| Health page | What ffmpeg lacks, from the test | Nothing: the test runs only when watching is on (or at the first stream) |
| Web | Player page, Play buttons, watch-first home, home choice, subtitle renderers | Hidden; the player code loads only on Play |
| Docker image | ffmpeg is jellyfin-ffmpeg 8.1.3 from Jellyfin's Debian repository, linked into /usr/local/bin | Used by the existing "convert new videos" job too |
| Example compose file | Passes /dev/dri with a group_add line | The NAS has its own compose file; nothing changes there unless it is edited |

Image size (arm64): main's published image is 214 MB compressed; the branch image is about
107 MB (measured with gzip, the registry's figure will differ a little). jellyfin-ffmpeg is one folder
of 93 MB with its own libraries; Debian's ffmpeg brings many shared libraries with it.

Nothing else runs differently with the switch off: no ffmpeg at start, no stream cache (the
folder `cache/stream` in the data folder is made and emptied at start), a 15-second housekeeping
tick that has nothing to do.

## What could go wrong on William's NAS

1. **The facts job on a busy disk.** The first pass reads every file's streams once: 273 files at
   about 50 ms each, 50 files per ten minutes, so about an hour in small steps. Files without their own
   index (TS, AVI) are read whole; there should be few. Watch the disk while downloads run.
2. **The migration.** It only adds tables and columns, after the usual copy `alphareign.v51.bak`
   (or the number main has then). A failure leaves the old database untouched.
3. **A different ffmpeg for "convert new videos".** jellyfin-ffmpeg 8.1 instead of Debian's 7.x.
   All seven libraries on the NAS have conversion off, so nothing converts today.
4. **The image pull.** A new base layer; the pull is smaller than today's image.
5. **Per-library access.** Code that filters titles by library runs for users with `all_libraries` 0
   only; nobody has that until an admin sets it.

## How to test it there, with the switch off

After the release agent publishes the version (as usual), and before anyone switches watching on:

1. The log shows migration 52 (or main's number) and no `streaming` warnings; the start is as fast as
   before (no ffmpeg test).
2. Health page: no new problems.
3. `GET /api/v1/jobs`: `read_media_facts` runs every ten minutes and succeeds.
4. `GET /api/v1/play/files/{id}/facts` (admin) for a few files: streams, `keyframes` above 0,
   `keyframesFrom` mkv-cues or mp4-index.
5. Settings, Streaming: "Watch in AlphaReign" is off; no Play buttons on title pages.
6. Downloads, imports, requests, Plex and Jellyfin links work as before; idle CPU as before.
7. Way back: the previous image tag and the database copy made before the migration.

Switching watching on there is a separate step, with Quick Sync passed into the container
(`devices: /dev/dri`, `group_add` with the render group), and with iris's permission for the test runs.

## Changes since this page was first written (fifth run)

- The conversion settings for software H.264 are now Jellyfin's (`-crf 23` under a `-maxrate`,
  light x264 options). This applies to streams only; the "convert new videos" job is unchanged.
- The admin sees Now playing on the Activity page; it lists nothing while watching is off.
- The migration is still 0052 and still only adds; nothing in this run changed the database.
