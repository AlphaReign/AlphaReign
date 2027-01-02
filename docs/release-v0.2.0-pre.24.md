**A pre-release for testing.** It is not offered to anyone on 0.1.14, and the `latest` image does not move. Image: `ghcr.io/alphareign/alphareign:v0.2.0-pre.24` (also `:pre`).

The database moves from schema 82 to 83. AlphaReign copies the database to `alphareign.v82.bak` in the data folder first. Going back needs that copy: see the end.

## The nightly search wastes less

The first full nights showed downloads that could not help. These are fixed:

- **A release counts as dubbed only if the dub is in a language you take.** `German.DL`, `PL.DUAL`, `iTALiAN.MULTi` or `LATINO.DUAL` no longer count for a library that takes English. `TV-DL` only says where the release came from, like `WEB-DL`. This holds everywhere a name is read: the night, season packs, missing episodes, the newest releases, file rules, and the list you see.
- **A torrent that nobody shares is not tried again and again.** When no peer answered, the same torrent rests for 7 days, whichever indexer offers it. One published less than two days ago rests for 12 hours. The next best release can be taken at once. You can still take a resting one by hand.
- **A torrent with only one seeder comes after the others of the same quality.**
- **Incomplete posts from one group.** When the posts of a group were incomplete for two episodes of a season, its other Usenet releases of that season come after the others of the same quality for a day. None is refused.
- **A dead Usenet post stops early.** Some servers send an empty article in place of one they no longer have. That now counts as missing, and other servers are asked. Before, such a post was downloaded to its end for nothing. The log has one line for each file and server, not one for each article.
- **The database waits for a busy disk less often** while the night stores what it found.

The list of a title says why a release rests or stands behind others.

## Moving files is safe when the server stops

Some changes move several files at once: renaming, putting a kept file back, moving a title to another library, and importing an album. AlphaReign now writes down what it is about to do before the first file moves. If the server stops in the middle, the next start puts everything back or finishes the work.

- **An album import no longer writes over files that are already there.** If AlphaReign also writes tags, an album needs up to twice its room for a short time.
- **Kept files go along when a title moves to another library.** You can put them back there, and they go after their 30 days as usual.
- **Kept files of titles you moved before this version cannot be put back.** They are removed after 30 days.
- **A file you put in by hand** has one name, not two, if the server stops at the very end.
- Files that a Mac lays beside others (`._name`) are not taken for videos, subtitles or tracks any more.

## Moving over from Sonarr and Radarr

- Pressing Go twice, or again after a lost connection, starts it only once.
- When a Go waits for Sonarr or Radarr, the page names the app that does not answer.
- If you chose just-in-time in the list, the page says when the watched files will be deleted, also after everything is done.

## Also new

- **Playing:** when an app can read the text subtitles inside the original file, it gets the original, and the server does not have to repackage it. When the picture changes to a larger one, the one before goes on until the new one has arrived.
- **Before a library becomes just-in-time, the web page asks,** because files that were watched are deleted then.
- **Quality profiles keep your order.** Ticking a quality on the web page no longer puts the whole list back into the standard order. The page shows the order that counts.
- **For apps:** a saved Sonarr, Radarr or Shoko can be tested without typing its key again, as long as the address stays the same. There is more about each release, setting and device to show.

## What was not tried yet

All of this was tried with made-up files, indexers and servers. These were **not** tried:

- a whole night on a real server with these changes;
- moving files on network disks (SMB, NFS) and on disks that are joined into one (mergerfs, Unraid, pools);
- Windows.

## Going back to pre.23

pre.23 does not open the newer database: it says so, stops, and changes nothing.

The copy of the database knows your files by the names they had before the update. If you renamed files, moved titles to another library or pressed Go since then, undo that first, in this version. Without that, pre.23 looks for them under the old names and takes them for gone.

1. Stop AlphaReign.
2. In the data folder, move `alphareign.db` away, and remove `alphareign.db-wal` and `alphareign.db-shm` if they are there.
3. Copy `alphareign.v82.bak` to `alphareign.db`, as the account AlphaReign runs as.
4. Start the image `v0.2.0-pre.23`.

What was changed, imported or watched after the update is then missing. Files on the disk stay as they are.

If you came from an older pre-release and left some out, the copy has the number of that one's database, such as `alphareign.v81.bak` for pre.21, and that is the image to go back to.
