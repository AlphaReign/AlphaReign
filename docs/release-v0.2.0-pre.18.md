**A pre-release for testing.** It is not offered to anyone on 0.1.14, and the `latest` image does not move. Image: `ghcr.io/alphareign/alphareign:v0.2.0-pre.18` (also `:pre`).

The database moves from schema 73 to 78. AlphaReign copies the database to `alphareign.v73.bak` first. Going back needs that copy: see the end.

## Before you update: the night search works by itself

- **It starts in the first night after the update, and asks nobody.** It looks for what is missing, and replaces files that lack something, such as the dub where your library prefers or requires dual audio.
- **To switch it off:** Settings, Downloads, Night search, "Look for everything once a night". To let it look only for what is missing, switch off "Also for a better file" there.
- **If you have a free account at an indexer, set a daily limit for it:** in the limits of that indexer, "Searches a day, at most". Without one, AlphaReign sends each indexer up to 300 calls in a night. That is fine for most paid accounts and too much for many free ones. With a daily limit, the night uses at most half of it.

## The night search

- Every night at 2 o'clock AlphaReign looks for every film, episode and album that was asked for and is missing. The hour can be changed.
- **Better files:** first the dub, then a better quality, and the release group of the season. Replacing files that have nothing from your preferred list is possible too, and is off at first.
- **Season packs for the dub:** where at least three episodes of a season, or half of it, are missing or lack the dub, AlphaReign takes one pack with both sounds instead of many single episodes. Only the episodes that gain something get a new file.
- **Limits:** at most 20 better files in one night, 300 calls to each indexer, and six hours. What was not reached goes first the next night. An indexer that says "enough" is left alone for that night.
- **Your files are safe:** a new file is first read to its end. It must be as long as the old one, and must lose neither the original sound, nor a dub, nor the subtitles. Nothing is replaced while somebody watches it, or after everybody who asked for it has watched it.
- **The old file is kept for 30 days** in the folder `.alphareign-replaced` of its library. This takes room beside the new files. When the disk gets too full, the oldest of them go first.
- **Put back:** Activity, Night search shows what was looked for, what was found, and which old files are still kept. "Put back" brings the old file back, and nothing better is looked for then. This can be undone. "Good enough" ends the search for one file.
- Files of a release you chose by hand are left alone.

## Subtitles and sound hold for the whole show

- Pick subtitles or a sound in one episode, and every episode of the show starts with them, on every device. "Off" is remembered too. Each profile has its own.
- Files differ, so AlphaReign keeps the language and the kind, and takes the track of each file that fits best.
- On your account page, "Subtitles and sound" sets what is used for shows you have picked nothing for. Remembering can be switched off there.
- The web player does this now. The apps need an update of their own for it.

## Small changes

- "Request a title" is gone from the side bar. Discover is a page of its own there, and that is where you ask for a title.
- Every import now waits while somebody watches the file it would replace.
- Replaced files are kept for 30 days in every library. Only a file you replace by a release you chose by hand is deleted at once, as before.

## Not tested yet

- Everything was tested with made films and made-up indexers only, not with real indexers over many nights.

## Going back to pre.17

pre.17 does not open the newer database: it says so, stops, and changes nothing. To go back:

1. Stop AlphaReign.
2. In the data folder, move `alphareign.db` away, and remove `alphareign.db-wal` and `alphareign.db-shm` if they are there.
3. Copy `alphareign.v73.bak` to `alphareign.db`.
4. Start the image `v0.2.0-pre.17`.

What was changed or watched after the update is then missing. Files on the disk stay as they are: what the night search replaced is not put back by this. If you want the old files, use "Put back" before you go back.

If you came from an older pre-release and left some out, the copy has the number of that one's database, such as `alphareign.v72.bak` for pre.16, and that is the image to go back to.
