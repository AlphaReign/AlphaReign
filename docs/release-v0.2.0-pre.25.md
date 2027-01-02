**A pre-release for testing.** It is not offered to anyone on 0.1.14, and the `latest` image does not move. Image: `ghcr.io/alphareign/alphareign:v0.2.0-pre.25` (also `:pre`).

The database moves from schema 83 to 84. AlphaReign copies the database to `alphareign.v83.bak` in the data folder first. Going back needs that copy: see the end.

This version is about moving over from Sonarr and Radarr when their folders lie beside the libraries AlphaReign has already.

## Titles follow their files

AlphaReign may know a title only by name: no file, no open request, no download. When the import finds files of it in an old folder, the title now goes into the library of that folder. Before, its files were left out. The preview says so for each title. If you take that library away again, the title goes back to where it was.

## Old folders can go into your libraries

The import makes a library for each old folder that was none. In the list you now choose for each of them: its files stay in a library of their own, or go into one of the libraries that are here.

- Only a library of the same kind can be chosen. If the name fits too, it is chosen beforehand: `kids-movies` goes to *Kids Movies*.
- The files get AlphaReign's names there, and the rules of that library count. The list shows the old and the new names first.
- A title whose place is taken there stays where it is, and the list says why.
- An old library that is empty at the end goes by itself. On the disk only empty folders are removed.
- **Undo** brings everything back: the files, their names, the titles and the old library with its settings.
- If Plex or Jellyfin reads the old folder, let it read the folder of the other library too, before you press Go.

## Renamed or copied, and how much room

The list tries it out and says for each old folder whether its files are **renamed** or **copied**. Renaming is done at once and needs no room. Files are copied when they go to another disk, and also between two mounts of one disk in a container. For copies the list says how much room they need and how much is free. If that is not enough, or AlphaReign may not write in one of the folders, Go does not begin.

## The media folder can be mounted one folder higher

To have the files renamed, mount one folder above both, your libraries and the old folders. AlphaReign finds its libraries there at the next start. It moves no file, and you type nothing.

1. Make a backup, and stop AlphaReign. Downloads that are on their way go on afterwards.
2. Change the mount, and keep its place in the container: `/disk/share/alphareign:/media` becomes `/disk/share:/media`. `AR_MEDIA_DIR` stays as it is. AlphaReign's account must be allowed to write in the old folders too.
3. Start AlphaReign. The log says *the media folder is another one, and the libraries were found in it*, and *Libraries* shows folders such as `alphareign/movies`.
4. If the log says *Nothing was changed*, stop it and mount the folder as before. Everything is as it was.
5. Then go to *Settings, Import*: preview, import, list. The list says *renamed* for the old folders.

**The way back:** stop AlphaReign, mount the folder as before, and start. It finds its libraries in the same way. That does not work while it knows files of a library outside its own folder: undo the Go and take that library away first.

It looks one folder higher or lower, not two. Plex and Jellyfin have mounts of their own and notice nothing. More is in [Moving over](https://github.com/AlphaReign/AlphaReign/blob/main/docs/takeover.md).

## When an old app is still needed

- Sonarr or Radarr stays *still needed* as long as it has files that AlphaReign does not see. The page says how many.
- Files that are not in the media folder are named for themselves, with the most likely reason first: the folder they are in is not in the media folder yet.
- You can say for each kind of what is left that it may stay as it is. Before, one press counted for all.
- The page asks the old apps once after a list, a Go or an undo. Until they have answered it says that it is looking, and shows no number it does not know.

## What was not tried yet

All of this was tried with made-up files and apps, on a Mac and in a Linux container. These were **not** tried:

- a real library with real Sonarr and Radarr;
- network disks (SMB, NFS) and disks that are joined into one (mergerfs, Unraid, pools);
- Windows.

## Going back to pre.24

pre.24 does not open the newer database: it says so, stops, and changes nothing.

The copy of the database knows your files and folders as they were before the update. If you pressed Go, renamed files or moved titles since then, undo that first, in this version. If you mounted the media folder one higher since then, mount it as before.

1. Stop AlphaReign.
2. In the data folder, move `alphareign.db` away, and remove `alphareign.db-wal` and `alphareign.db-shm` if they are there.
3. Copy `alphareign.v83.bak` to `alphareign.db`, as the account AlphaReign runs as.
4. Start the image `v0.2.0-pre.24`.

What was changed, imported or watched after the update is then missing. Files on the disk stay as they are.

If you came from an older pre-release and left some out, the copy has the number of that one's database, such as `alphareign.v82.bak` for pre.23, and that is the image to go back to.
