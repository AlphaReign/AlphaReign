**A pre-release for testing.** It is not offered to anyone on 0.1.14, and the `latest` image does not move. Image: `ghcr.io/alphareign/alphareign:v0.2.0-pre.16` (also `:pre`).

The database moves from schema 71 to 72. AlphaReign copies the database to `alphareign.v71.bak` first. Going back needs that copy: see the end.

## The web player has its own bar

- While you look for a place, the bar shows a small picture of it, with the time and the name of the chapter. The pictures are those AlphaReign makes at night since pre.15. A film that has none yet shows only the time.
- The bar has lines for the chapters and marks the parts that can be skipped.
- It has buttons for 10 seconds back and forward, sound, speed, picture in picture, full screen, and another screen where the browser knows one.
- It works with the mouse, a finger, the keys and a screen reader. Space or K: play and pause. Left and right: 10 seconds. Up and down: sound. F: full screen. M: mute.
- Lines of subtitles the browser draws stand above the bar while it is shown.

## The check of a new file

- Before a new file takes the place of an old one, AlphaReign reads it to its end, to be sure that nothing in it is broken. The graphics chip now does this where it can. Where it complains, the processor reads that piece again and has the last word. H.264 films up to 1080p are still read by the processor on most machines.
- The card "Unwanted files" shows how far the check is, how long it still takes, and whether it waits because somebody watches.
- The check is done in pieces of five minutes. When AlphaReign is stopped it goes on where it was.

## Kept versions go on after a stop

- A version of a film is made in pieces of about five minutes. A stop, a restart or an update costs only the piece that was being made. Before, it began anew.
- **This update itself still costs what pre.15 has half made:** that version, and a check that is running, begin again from the start. Nothing else is lost, and the original stays until the new file is whole.
- While a version is made in pieces it needs its space twice. Where there is not enough, it is made in one go as before.

## Small repairs

- When the first player of a device fails with a repackaged file, its second player now gets the file as it is, if it can play that.
- An episode that was watched to its end no longer comes back into "Continue watching".
- Library page: after a letter is pressed, the row of filters is out of sight and no longer half under the top bar.

## Not tested yet

- The times on a small NAS are not measured, and neither is what its graphics chip says about a damaged film. On a Mac, one hour of a made film in 4K took about 6 minutes on the chip and 9 on the processor.
- Everything was tested with made films only.

## Going back to pre.15

pre.15 does not open the newer database: it says so, stops, and changes nothing. To go back:

1. Stop AlphaReign.
2. In the data folder, move `alphareign.db` away, and `alphareign.db-wal` and `alphareign.db-shm` if they are there.
3. Copy `alphareign.v71.bak` to `alphareign.db`.
4. Start the image `v0.2.0-pre.15`.

What was changed or watched after the update is then missing.

If you came from an older pre-release and left some out, the copy has the number of that one's database, such as `alphareign.v69.bak` for pre.14, and that is the image to go back to.
