**A pre-release for testing.** It is not offered to anyone on 0.1.14, and the `latest` image does not move. Image: `ghcr.io/alphareign/alphareign:v0.2.0-pre.19` (also `:pre`).

The database moves from schema 78 to 79. AlphaReign copies the database to `alphareign.v78.bak` first. Going back needs that copy: see the end.

## Moving over from Plex, Jellyfin, Sonarr and Radarr

AlphaReign can bring in a library that other apps look after. You find it under Settings, Import. Nothing starts by itself.

- **What comes in:** the files where they are, with their own dates. The titles Sonarr and Radarr know, also those they still wait for. And from Plex and Jellyfin what each person has watched, and where they stopped, for everybody who is linked to an account here.
- **First a preview.** It shows what would come in, what is here already, and what is left out and why. Only when you press Import does anything come in. You can import again later: the new preview shows what changed since.
- **Nothing is written to the other apps.** They are only read, and go on as before.
- **What comes in is left alone.** AlphaReign does not change, rename, convert, replace or delete these files, and downloads nothing for these titles. That holds until a later version can take them over, after you have said yes to a list of what it would do. Until then you can watch everything in AlphaReign, and Sonarr and Radarr stay in charge.
- Old watch marks start nothing: nothing is deleted and nothing is fetched because of them.
- **The way out:** remove the library from AlphaReign under Settings, Libraries. It forgets the titles, and every file stays where it is. Do this only with a library that the import made: a library you had before would lose its other titles as well.
- **What you need:** the files must be in the media folder AlphaReign sees, and a TMDB key must be set.

**This was only tested with made-up libraries.** It has not been tried with real servers, nor with very large libraries, where a preview may take long. Please look through "Left out, and why" in the preview. If something is left out wrongly, or a file is put with the wrong title, tell us in an issue: which app it came from, and what the line says.

## The picture gets smaller only for a reason

- Until now, a film that stopped a few times got a smaller picture, whatever the cause, and kept it. AlphaReign now measures while it sends: was it the connection, the server, or neither?
- **Smaller only when that helps:** when the connection or the server's own converting was too slow. Then you get the best picture that fits, often still in full size. Otherwise the film first starts again from the same place, then in full size in another way, and only then smaller.
- **Larger again:** after five minutes without a stop, and when the connection has room, the picture becomes larger again. If that does not hold, AlphaReign waits longer, and after a second time it leaves it for that film.
- **A quality you picked yourself** stays for three stops. Then the film goes on, and the player says: "1080p kept stopping, so AlphaReign chooses the quality for now." A limit from the settings always stays.
- The admin's page and the log say what the limit was.
- **On the web** all of this works now. **The Apple apps** get the better choice at once; going back to the larger picture during a film comes with their next update. Until then a film is back in full quality the next time it is started.

## Repairs

- Downloading a season twice at the same moment, as with a double tap, could end in an error. Now it is one download.
- A watch mark that came from Plex or Jellyfin stays when that server no longer has the film. Before, the mark was taken back.
- Files that "Find files" finds keep their own date, so old files do not show up as new.

## Going back to pre.18

pre.18 does not open the newer database: it says so, stops, and changes nothing. To go back:

1. Stop AlphaReign.
2. In the data folder, move `alphareign.db` away, and remove `alphareign.db-wal` and `alphareign.db-shm` if they are there.
3. Copy `alphareign.v78.bak` to `alphareign.db`.
4. Start the image `v0.2.0-pre.18`.

What was changed, imported or watched after the update is then missing. Files on the disk stay as they are. Imported titles are not in the older database, and pre.18 does not know that they are to be left alone: do not look for their files with "Find files" there if Sonarr and Radarr still look after them.

If you came from an older pre-release and left some out, the copy has the number of that one's database, such as `alphareign.v73.bak` for pre.17, and that is the image to go back to.
