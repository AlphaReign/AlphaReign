**A pre-release for testing.** It is not offered to anyone on 0.1.14, and the `latest` image does not move. Image: `ghcr.io/alphareign/alphareign:v0.2.0-pre.23` (also `:pre`).

The database stays as it is in pre.22 (schema 82).

## AV1 stands behind other releases

Most Apple TVs cannot play AV1, so the server has to convert such a file each time somebody watches it.

- **A release in AV1 stands behind every other release of 720 lines or more.** It is taken when nothing else fits as well.
- **A release much smaller than the file there stands behind the others of its quality.** It is most likely a worse picture, whatever its name says.
- **The page says why,** in a sentence beside the release, in the report of the night, and in the history.
- **A dub that is here only in AV1 gives way** to one in H.265 or H.264 when that comes. The old file is kept for 30 days.
- **For a better quality alone, AV1 does not take the place of another codec.**

Who wants AV1 writes `AV1` into the preferred words of a library. Then it counts like any other.

## "Replace the file" does not delete first

When somebody reports a problem and you choose *Replace the file*, the file now stays until the new one is in its place. Then the old one is kept for 30 days, and you can put it back. If no other release is found, the file stays, and each night looks again. Before, the file was deleted at once.

*Delete and search again* at a file still deletes it at once.

## Also new

- **New files with secrets are closed from the start.** Copies of the database, lists and logs no longer take over wide rights of the folder they are in, as can happen on a Synology or another NAS.
- **Backups:** only copies that the server made itself are counted, aged and removed. A copy you made by hand stays.
- **A new file that could not be checked on a busy machine is not refused any more.** The old file stays, and the import is tried again.
- **A helper program that breaks off is not held against the file.** When ffmpeg, ffprobe or an unpacker is ended by the system, as when memory runs out, or crashes, the work is tried again, three times at most. No file of your library is deleted for it, and no release is refused for good. Only when an unpacker was ended three times is the folder of that download emptied, and the release is kept off for 12 hours.
- **Work that breaks off while the server stops does not count as a try.** It goes on after the next start.
- The release list of a movie no longer says "episode".
- Clearer words on some pages, and corrections in the docs for apps.

## Going back to pre.22

Stop AlphaReign and start the image `v0.2.0-pre.22` with the same data folder. The database needs no change.
