**A pre-release for testing.** It is not offered to anyone on 0.1.14, and the `latest` image does not move. Image: `ghcr.io/alphareign/alphareign:v0.2.0-pre.21` (also `:pre`).

The database moves from schema 80 to 81. AlphaReign copies the database to `alphareign.v80.bak` first. Going back needs that copy: see the end.

## Before you update: who can read the data folder

AlphaReign's database holds passwords and keys. On Linux and macOS, only the account AlphaReign runs as can now read it, its copies, the backups and the logs. Older files are closed at the first start. **If another account copies your backups or reads the logs, it must now run as the same user or as root.**

## The nightly search brings more, and does not give up after one bad download

- **A download that fails gives its place to another.** Until now one bad season pack could use up the whole night. Now the next best release for the same episodes comes first, and then what was left out. This also works when the night had already finished, until six hours after it began.
- **Up to 60 better files in one night** instead of 20, or up to three whole seasons. It is fewer when they would take more than a tenth of the free room on the disk, or more time than the night has left. If you set a number yourself, it stays. What is missing does not count, and each indexer still gets 300 calls in a night at most.
- **The report says more:** which downloads failed and why, what came instead, and when the disk or the hours had room for fewer files. It is under Activity, Night search.

## Season packs that were refused by mistake

- **Shows with two ways of counting:** for some shows, only the later seasons are numbered differently by the people who post them. Packs of the first season were then loaded whole and refused, because no file seemed to fit. Now each episode without another number counts with its own. The same is repaired for importing by hand and for the search for whole seasons.
- **Usenet posts whose files have no ending:** AlphaReign now looks at how a file begins, not only at its name. Archives are unpacked, and videos get their ending and, where the post says it somewhere, their episode.
- **Bad posts stop early:** the first piece of every file is looked at before the rest is loaded. A post that holds nothing usable, or only other episodes, now costs a few MB and not several GB.
- **Packs that were refused for these reasons may be taken again.** AlphaReign takes them off the blocklist once, with this update. What you blocked yourself stays blocked.

The new ways of reading posts were tested with made-up posts only. If a download ends with a reason that looks wrong to you, tell us in an issue.

## Passwords, keys and backups

- Keys and passwords no longer appear in the log, also not at the level debug. **Logs from before may still hold some: delete them before you share them.**
- A password inside an address, such as that of a proxy, is no longer shown. When you change the host, you type it again.
- A restore that fails changes nothing, and the database kept by the last restore can be put back.

## Small things

- The page of a title now says that a file is deleted only after everyone who requested it has watched it.
- A fault in AlphaReign while it handles a download ends that download only, with a reason you can read.

## Going back to pre.20

pre.20 does not open the newer database: it says so, stops, and changes nothing. To go back:

1. Stop AlphaReign.
2. In the data folder, move `alphareign.db` away, and remove `alphareign.db-wal` and `alphareign.db-shm` if they are there.
3. Copy `alphareign.v80.bak` to `alphareign.db`, as the account AlphaReign runs as.
4. Start the image `v0.2.0-pre.20`.

What was changed, imported or watched after the update is then missing, and packs that were refused before are refused again. Files on the disk stay as they are. The files that were closed stay closed, which pre.20 does not mind.

If you came from an older pre-release and left some out, the copy has the number of that one's database, such as `alphareign.v79.bak` for pre.19, and that is the image to go back to.
