**A pre-release for testing.** It is not offered to anyone on 0.1.14, and the `latest` image does not move. Image: `ghcr.io/alphareign/alphareign:v0.2.0-pre.10` (also `:pre`).

The database moves from schema 61 to 62. AlphaReign copies the database to `alphareign.v61.bak` first. Devices stay signed in, and downloads that were being prepared go on.

## Dolby Vision without another picture (Profile 5)

- Such a film can now be converted for a screen without Dolby Vision. Before, the conversion ended at once or the picture was black.
- A small server is often too slow for it. A film in 1080p then starts in 720p. A larger film gets one short try at 480p. If that is too slow as well, a sentence says so and names what helps.

## Watching

- A conversion that cannot keep up ends with a sentence instead of stuttering. The next start makes a smaller picture.

## Downloads for phones and tablets

- Preparing a download never keeps anybody from watching. It stands still while the server is needed.
- A preparation that fails is tried four times, with pauses of 5 minutes, 30 minutes and 2 hours. Then My settings and the app show the reason and "Try again".
- Prepared files have a limit, 30 GB, and are removed after 7 days if no device fetches them. Both are in Settings, Streaming. The disk also keeps its minimum free space.
- A download follows its film when a better file takes the place of the old one.
- A download link stops at once when a profile may no longer see the title.
- An episode removed from a device stays away until somebody asks for it again.
- An old "not watched" from a device that was offline no longer removes a newer resume point.

## The app

Build 9 goes on working. Somebody who watches in build 9 during the update has to start the film again; build 10 goes on by itself. Build 10 also shows what the server waits for, and has "Try again".

## Going back to pre.9

pre.9 does not open the newer database: it says so, stops, and changes nothing. To go back:

1. Stop AlphaReign.
2. In the data folder, move `alphareign.db` away, and `alphareign.db-wal` and `alphareign.db-shm` if they are there.
3. Copy `alphareign.v61.bak` to `alphareign.db`.
4. Start the image `v0.2.0-pre.9`.

What was changed or watched after the update is then missing. Films and series on the disk are not touched.

## Good to know

AlphaReign can take up to 30 seconds to stop while it prepares a download. This was so before, too.
