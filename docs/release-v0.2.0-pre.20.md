**A pre-release for testing.** It is not offered to anyone on 0.1.14, and the `latest` image does not move. Image: `ghcr.io/alphareign/alphareign:v0.2.0-pre.20` (also `:pre`).

The database moves from schema 79 to 80. AlphaReign copies the database to `alphareign.v79.bak` first. Going back needs that copy: see the end.

## Moving over, part 2: the list

Since pre.19, AlphaReign can bring in a library that Sonarr and Radarr look after, and leaves those files alone. Now it can also show what it would do with each of them once it looks after them. You find the list under Settings, Import, in the card "What AlphaReign will do with your files".

- **It starts nothing.** It is only a list. No file is changed, moved or deleted because of it, and nothing is downloaded. Carrying it out ("Go") comes with a later version.
- **In short:** how many files stay as they are, get another name, move, are converted, are looked for in better quality, are missing and would be fetched, or would be deleted, and about how much room that takes.
- **Their rules and ours, side by side:** quality profiles, size limits, folders, tags, names, and what Sonarr and Radarr look out for. Where you can choose, pick theirs or ours and make the list again. Nothing that deletes is chosen for you. What AlphaReign cannot take over is named.
- **File by file:** every title with its files, what would happen to each, and which rule is the reason.
- **Warnings** come first, for example when Radarr still looks after the same folders.
- Sonarr and Radarr are only read. They go on as before.

**This was only tested with made-up libraries,** not with a real Sonarr or Radarr. If a line in the list looks wrong, tell us in an issue: what the line says, and what you expected.

## Repairs

- **Signed out means stopped:** a device that is signed out stops playing and listening at once.
- **Pages are up to date by themselves:** requests, problems, notices, the history, versions and notifications now also change on the page when AlphaReign does something in the background.
- **A slow start is not a broken film:** on a slow line, the web player took a first picture that was still on its way after 45 seconds for a film that cannot play. Now it waits.
- **Downloads in a browser:** each browser now has its own downloads, and a version that did not play there is not offered to it again.
- **Smaller versions of a deleted film** go within a minute, not after a day. If the film is kept to be put back, they still stay for the day.
- **Stopping a download that had finished** marked it as cancelled. Now it stays finished.
- **Copies of the database,** such as the backup and the one made before an update, cannot be read by other accounts on the computer while they are written. When a copy is ready, it has the same rights as the database itself. The short-lived copy for the list stays closed to others throughout.

## For the apps: the admin's pages

Everything an admin does on the web can now also be built into an app. The settings describe themselves: the server says which there are, what they are called and what can be chosen, and the web app already draws its settings from that. The contract for it is in `docs/streaming/admin.md`. **The apps do not have these pages yet; they get them with a later update.** Only admins can use them, never a child's profile.

## Going back to pre.19

pre.19 does not open the newer database: it says so, stops, and changes nothing. To go back:

1. Stop AlphaReign.
2. In the data folder, move `alphareign.db` away, and remove `alphareign.db-wal` and `alphareign.db-shm` if they are there.
3. Copy `alphareign.v79.bak` to `alphareign.db`.
4. Start the image `v0.2.0-pre.19`.

What was changed, imported or watched after the update is then missing. Files on the disk stay as they are. What you imported with pre.19 is in the copy and is still left alone.

If you came from an older pre-release and left some out, the copy has the number of that one's database, such as `alphareign.v78.bak` for pre.18, and that is the image to go back to.
