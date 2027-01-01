**A pre-release for testing.** It is not offered to anyone on 0.1.14, and the `latest` image does not move. Image: `ghcr.io/alphareign/alphareign:v0.2.0-pre.17` (also `:pre`).

The database moves from schema 72 to 73. AlphaReign copies the database to `alphareign.v72.bak` first. Going back needs that copy: see the end.

## Search and Discover are two pages

- **Search** finds only what is in your libraries, and asks nothing outside. Filter by library, films, series or anime, genre, years, watched or not, and what is here or still missing. When nothing is found, one button looks for the same words in Discover.
- **Discover** is for everything else: this week's trends, what is popular, what is coming soon, what is on the air, and what is recommended for you. Genre, years, rating and order work there, also together with words.
- Each title in Discover says how it stands here: in the library, downloading, requested, or waiting for an admin. The lists leave out what you have already; a switch shows it.
- "Recommended for you" leaves out what you have watched.
- A child's profile has Search, and no Discover.

## Films on the Apple TV

- Some HEVC films stood still after a few seconds on an Apple TV when they were sent without converting. The likely cause is repaired: these files name a far higher picture level than they need, higher than Apple allows. AlphaReign now names the level the picture really needs. The picture is not converted for this, and your file is not changed.
- A few small H.264 films did not start at all. They get the same repair, but there it is less sure that this was the reason.
- When such a film still fails, the next try keeps its full size, up to 1080p. The log then says which kind of picture failed.
- A film that failed before on a device is tried again without converting after this update.

## Signing in on the web

- After signing in, the page goes on by itself. Before, it could stay on the sign-in page until you reloaded it. This is for AlphaReign, Jellyfin and Plex accounts.

## Repairs

- **Kept versions and the space limit:** versions made for your devices do not count towards the space limit, so they never cause an original to be deleted.
- A sound track that ends early no longer ends the film.
- If you jump to the end by mistake and go back, AlphaReign keeps your place.
- A download made ready for a device stays, also when the original is replaced.
- Stopping AlphaReign no longer counts as a failed try, and a file that is away for a moment does not hold up the others.
- **Usenet:** a download with missing parts no longer waits for ever for a server that does not answer. After about an hour the next release has its turn.
- The list of letters in the library has only one group for signs and digits.
- "Try again" after a start that failed no longer begins paused.

## Not tested yet

- The repair for the Apple TV could not be tried on a real one. On a Mac these films played before it too, so a Mac cannot show it.
- Signing in with Jellyfin and Plex was tried in a browser with a stand-in for them, not with real accounts.
- Everything was tested with made films only.

## Going back to pre.16

pre.16 does not open the newer database: it says so, stops, and changes nothing. To go back:

1. Stop AlphaReign.
2. In the data folder, move `alphareign.db` away, and remove `alphareign.db-wal` and `alphareign.db-shm` if they are there.
3. Copy `alphareign.v72.bak` to `alphareign.db`.
4. Start the image `v0.2.0-pre.16`.

What was changed or watched after the update is then missing.

If you came from an older pre-release and left some out, the copy has the number of that one's database, such as `alphareign.v71.bak` for pre.15, and that is the image to go back to.
