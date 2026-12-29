**A pre-release for testing.** It is not offered to anyone on 0.1.14, and the `latest` image does not move. Image: `ghcr.io/alphareign/alphareign:v0.2.0-pre.13` (also `:pre`).

The database moves from schema 66 to 67. AlphaReign copies the database to `alphareign.v66.bak` first. Going back needs that copy: see the end.

Everything here is about the rules for unwanted files (Settings, Quality, "Unwanted files") that look for another release. A rule that is off stays off.

## Languages stay

- Another release must have sound in the language the old file begins with. It must also have every other language of the old file that is the title's own or is named in "Languages of releases". Else the old file stays.
- A release whose name gives its languages and lacks one of these is not downloaded.
- When the new file begins in another language, AlphaReign still starts with the one that was heard first before, in the browser, the apps and downloads. The file itself is not changed, so Plex and Jellyfin go by its own mark.
- A release you chose by hand begins as it says itself.
- Some browsers play only the first sound track of a file. AlphaReign then converts the file for them, and says why.

## Season packs

- A season pack that comes as a torrent is judged by its first wanted episode, before the rest is downloaded. When a rule, a language or the picture is wrong, the rest is not downloaded and the search goes on.
- A wrong length, or a file that cannot be read, can be the fault of one episode alone. Then a second episode is looked at first.
- Season packs from Usenet are still downloaded whole.

## A little shorter: you decide

- A disc often lacks the recap or the preview of the stream. When another release is right in everything else and 5 to 12 % shorter, it does not replace the file by itself. "Unwanted files" shows both lengths and the button "Take the shorter one". The page of the title shows it too.
- For a season pack, the button takes every episode the pack is offered for, and says how many.
- The offer stays for 7 days, and the search goes on meanwhile. What you take is read to its end first, and the old file is kept for 30 days.
- More than 12 % shorter is refused, as before.
- Torrents that were refused for a few minutes before this update and still seed are offered now, so they need not be downloaded again.

## Going back to pre.12

pre.12 does not open the newer database: it says so, stops, and changes nothing. To go back:

1. Stop AlphaReign.
2. In the data folder, move `alphareign.db` away, and `alphareign.db-wal` and `alphareign.db-shm` if they are there.
3. Copy `alphareign.v66.bak` to `alphareign.db`.
4. Start the image `v0.2.0-pre.12`.

What was changed or watched after the update is then missing. If a rule replaced a file meanwhile, the old database does not know the new one until the library is scanned.
