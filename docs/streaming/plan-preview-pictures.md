# Plan for 0.2.0-pre.15: small pictures while seeking

**Built** in 0.2.0-pre.15, all but part 5 (how it is: `engine.md`, "Small pictures while seeking"; the contract: `api.md`). A person who moves along the bar sees what is there: on the Apple TV in its own player, in the web player and in the other apps
on their own bar. A picture every 10 seconds, 320 wide.

## What decides the cost: reading the film, not making pictures

Measured on the development Mac with a 2-minute 4K file (H.264, 904 MB, a keyframe every 4 s):

| Way | Time for 2 minutes of film | Read from the disk |
| --- | --- | --- |
| ffmpeg reads the whole file and decodes only keyframes | 1.4 s (about 35 ms of processor for each keyframe) | all of it |
| ffmpeg begun anew at each of 12 places | 4.9 s | little |
| one ffmpeg with 12 inputs | 4.1 s, 600 MB of memory | little |

A film of 60 GB read whole keeps a disk busy for some 7 minutes, and begun 720 times ffmpeg costs more than the pictures. So: the server
knows where every keyframe is (the index it reads for remuxes), reads only the 720 it needs, about 1 GB, and hands them to one ffmpeg.
Files without such an index (TS, AVI) are read whole, only up to a size.

## Parts, in this order

1. **Picking keyframes.** The index keeps the place in the file beside the time, for MKV and MP4; a small reader takes those pictures out.
   Test: the same pictures as from ffmpeg itself.
2. **One small video per file:** H.264, 320 wide, each picture a keyframe, 10 s apart, HDR made SDR in the simple way (such a small picture
   may be a little pale). It is all that is kept. Made at night by the work that also listens for openings: the same hours, lowest priority,
   one file at a time, stops while somebody watches or something is converted. Newest files first, and what somebody is watching.
3. **The I-frame playlist** for the Apple TV: `EXT-X-I-FRAME-STREAM-INF` in the master playlist, pointing into that video. Files that play
   as they are have no master playlist; the app gets the address of the playlist beside `urls.file`.
4. **Sheets** for players that draw their own bar: 10 by 10 pictures as one JPEG, made from the small video when first asked for, not kept
   for good. In the answer to a start, null when not made:
   `"previews": {"url": "/stream/{t}/trickplay/{n}.jpg", "interval": 10, "width": 320, "height": 180, "columns": 10, "rows": 10}` in `urls`.
5. **Web player:** the bar is the browser's own today, which cannot show pictures. It needs a bar of our own (play, time, volume, full
   screen, keys, touch). This is the largest part, and useful for skipping and Up next too. **Built in 0.2.0-pre.16** (`web/src/components/player-bar.tsx`).
6. **What is there already:** Jellyfin's `.trickplay` folders and `.bif` files beside a film are used when their times fit, so a library
   that has them costs nothing.
7. Setting (on, off, per library), space used in Settings, pictures removed with the file, device downloads get the small video too.

Parts 1 to 3 are one release for the Apple app; 4 and 5 can follow in the next.

## What a small NAS pays (calculated, to be measured before part 2 is switched on)

| | Film, 2 h, 4K | Episode, 45 min, 1080p |
| --- | --- | --- |
| Pictures | 720 | 270 |
| Processor, one core of a Celeron J4125 (about 7 times slower than here) | about 3 min | under 30 s |
| Read from the disk | about 1 GB | about 100 MB |
| Kept | about 5 MB | about 2 MB |

A library of 1,000 films and 10,000 episodes: about 25 GB kept, and some 130 hours of work, so a month at 5 hours a night. New files are
done the same night. AV1 cannot be decoded by such a chip and takes longer. Before building part 2: one film and one episode on the NAS, for
the time, the reading and whether somebody who watches notices it.

## For the owner to decide

- On for all libraries at first, or only where switched on? Decided: on, with the space shown and a switch for each library.
- A bar of our own in the web player in this release or the next? Decided as recommended: the next.
