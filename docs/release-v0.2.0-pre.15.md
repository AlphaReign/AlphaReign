**A pre-release for testing.** It is not offered to anyone on 0.1.14, and the `latest` image does not move. Image: `ghcr.io/alphareign/alphareign:v0.2.0-pre.15` (also `:pre`).

The database moves from schema 69 to 71. AlphaReign copies the database to `alphareign.v69.bak` first. Going back needs that copy: see the end.

## Small pictures while seeking: made now, shown later

- AlphaReign now makes small pictures of your films and episodes, one for every 10 seconds, so that a player can show what is at a place while you look for it.
- **The web player does not show them yet.** It gets its own bar in a later version, and an app needs a build that knows them. This version makes them, so that they are there by then.
- **They need nights.** They are made from 1:00 to 5:59, one file at a time, at the lowest priority, and everything stops while somebody watches. What somebody is in the middle of and what came in the last 14 days comes first, then what is watched most, then the rest. A large library takes many nights. We expect about five minutes for a film of two hours in 4K and under half a minute for an episode on a small NAS. That is reckoned from a faster computer, not measured on a NAS. ffmpeg took up to 430 MB of memory meanwhile.
- **They need space:** 1 to 2 MB for each hour of film, in the folder `previews` of the data folder. Your films are only read, never changed.
- Pictures that another program left beside a film (`.bif` files, `.trickplay` folders) are taken when they fit its length.
- **To switch them off:** Settings, Quality, "Pictures while seeking". There is a switch for each library, and the space used. Switching a library off removes its pictures. They are on for every library after the update.
- Tested with made films only. Some interlaced films (1080i) may stay without pictures.

## One page for the library

- Library has one page with two views: "To watch", sorted and filtered, and "Catalogue", with the state of each title, where several can be selected. A child's profile has only what it may watch.
- Sort by name, date added, year, rating or last watched, either way round. Filter by one or more genres, decade, rating, and watched, started or not watched. By name, a row of letters jumps to a place in the list.
- The choice is remembered for each person and each library, on every device.
- The list is read in parts as you scroll, and a large library opens much faster.

## Small repairs

- Files on a disk that is switched off no longer keep the others from being read.
- The lines of the "Skipping" card on My settings, and of the player's menu, no longer break in odd places.

## Going back to pre.14

pre.14 does not open the newer database: it says so, stops, and changes nothing. To go back:

1. Stop AlphaReign.
2. In the data folder, move `alphareign.db` away, and `alphareign.db-wal` and `alphareign.db-shm` if they are there.
3. Copy `alphareign.v69.bak` to `alphareign.db`.
4. Start the image `v0.2.0-pre.14`.

What was changed or watched after the update is then missing. The folder `previews` is not used by pre.14 and can be deleted.

If you came from an older pre-release and left some out, the copy has the number of that one's database, such as `alphareign.v66.bak` for pre.12, and that is the image to go back to.
