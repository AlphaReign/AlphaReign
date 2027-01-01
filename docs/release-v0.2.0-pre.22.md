**A pre-release for testing.** It is not offered to anyone on 0.1.14, and the `latest` image does not move. Image: `ghcr.io/alphareign/alphareign:v0.2.0-pre.22` (also `:pre`).

The database moves from schema 81 to 82. AlphaReign copies the database to `alphareign.v81.bak` first. Going back needs that copy, and is different once you have pressed Go: see the end.

## Moving over from Sonarr and Radarr: the Go

Until now AlphaReign could bring in a library that Sonarr and Radarr look after, and show a list of what it would do with each file. Now it can do what the list says. It is under Settings, Import.

- **Nothing starts by itself.** This update changes no file that came in by the import. They stay left alone until you press **Go**. If you never press it, everything stays as it is. After the Go there are no more questions.
- **What the Go does.** It takes one title after the other: gives files and folders the names in the list, and then looks after the title as after every other. What Sonarr and Radarr still waited for is asked for at the end. From then on your rules count, also for better files at night and for converting, if a library is set to that.
- **Everything, one library, or one title.** Try one title first. Look at it in your player, and undo it if you like. Then take one library, then the rest.
- **Each title is compared with the list first.** If a file is new, gone or different since the list was made, the title stays as it is, and the page says why. Nothing is ever written over.
- **Sonarr and Radarr must let go first.** There is no Go for a title that one of them still monitors, as both would change the same files. The page names the app and says how to stop it without deleting a file. AlphaReign writes nothing to them, and remembers what they waited for.
- **You can pause it, stop it, and undo it,** for one title or for all. The old names and folders come back. A title that was undone is left alone again. To take it over after all, make a new list first: the page says so, and there is no Go for it until then. If the server stops in the middle, it goes on by itself after the next start.
- **The page says when it is done:** that Sonarr and Radarr are not needed any more, or what is left until then. It removes nothing, and says how to switch the old apps off safely.

### Plex and Jellyfin can stay

They can stay for good. Nothing in them is changed. AlphaReign only asks them to look at a library again after files moved, as it did before. What was watched stays marked in AlphaReign. The page shows which folder each of them must read.

### What is deleted

- The Go deletes nothing, with one exception: if you chose just-in-time in the list, it deletes what was watched. The number of files is shown beside the button before you press it.
- **Originals are kept.** When a file that came in is later replaced by a better one, or converted, the original is kept until the whole takeover is done, and for 30 days more. You can put it back. So converting a library can need up to twice its room for that time. AlphaReign converts a file only when there is room for it, and says when it waits for room.

### What was not tried yet

It was tried with made-up libraries, with a server that is stopped at every step, and with the real Sonarr, Radarr and Jellyfin on one Mac. These were **not** tried:

- a Go with a real Plex: only a stand-in was used;
- a large real library in one Go;
- network disks (SMB, NFS), and disks that are joined into one (mergerfs, Unraid, pools);
- Windows.

If your files are on one of these, take one title, and look at the files and your player before you go on. Access lists and extra attributes stay when a file is renamed, and are lost when it is copied to another disk or converted. And as before every large change: a backup of what you cannot get again is a good idea.

## A better file takes its place without a gap

When a better file has the same name as the one it replaces, the two now change places in one step. Before, a stop of the server at a bad moment could leave the library without that file. Now the old file is there until the new one is. The same holds for converted files.

- **An import that is broken off by a stop of the server is finished, or done again, at the next start.** Before, a video with a new name could stay in the library unknown, and its download was marked as failed. A hidden file that a broken off import left in a library folder is removed too.
- **A kept original is never written over,** also when the same file is replaced twice within a second. Before, the second one could take the place of the first.

Known limit: on disks without hard links, such as ExFAT and some network disks, there is a short moment in a replacement in which the file has no name in its place. If the server stops just then, the next start repairs it.

## One count of the free room

The nightly search, downloads, converting and the takeover now count on the same free room. Each takes into account what the others still have to write, so that together they do not fill the disk. What a takeover hands over also goes last in the night, so that a whole new library does not take the places of what was there before.

## Going back to pre.21

pre.21 does not open the newer database: it says so, stops, and changes nothing.

**If you pressed Go, undo it first,** in this version, with *Undo all of it*. The copy of the database knows the files by their old names. Without the undo, pre.21 looks for them there and takes them for gone.

1. Stop AlphaReign.
2. In the data folder, move `alphareign.db` away, and remove `alphareign.db-wal` and `alphareign.db-shm` if they are there.
3. Copy `alphareign.v81.bak` to `alphareign.db`, as the account AlphaReign runs as.
4. Start the image `v0.2.0-pre.21`.

What was changed, imported or watched after the update is then missing. Files on the disk stay as they are.

If you came from an older pre-release and left some out, the copy has the number of that one's database, such as `alphareign.v80.bak` for pre.20, and that is the image to go back to.
