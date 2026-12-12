# The watch-first home

What a person sees on the home page when watching is on and they chose the watch-first home (the
default for users). Every row is worked out on the server for that person alone
(`GET /api/v1/play/home`, `crates/ar-server/src/home.rs`), only from the libraries they may see. A
row with nothing in it is not sent. Clients show the rows in the order given.

"Watched" for a person means: marked watched (by them, by playing past the watched mark, or synced
from Plex or Jellyfin), or played past the mark (90 % by default). "Started" means a resume point
of at least a second.

| Row | What is in it | Order | Tile |
|---|---|---|---|
| Continue watching | Films and episodes they stopped in, whose file is still here | Last played first | Plays from where they stopped; a bar shows how far |
| Next up | For each series they watched an episode of: the episode after the furthest one watched. Also when that episode is not downloaded yet, still downloading, not aired yet or not available: the tile says so ("Not downloaded yet", "Downloading", "Airs Jun 14") and opens the series | Episodes that can be played first, then those still to come; each group by their last watch | Plays the episode |
| New episodes | Episodes aired in the last three weeks of series they started, not watched | Newest air date first | Plays it, or says why it cannot yet |
| Recently added | Titles with files added in the last 30 days. A series is one tile however many episodes came: "S2 E5", "Season 2 · 10 episodes", "12 new episodes". Films they watched are left out | Newest file first | A film plays; a series opens |
| Shows you started | Series they watched part of, with aired episodes still to watch: "12 of 24 watched" and a bar | Last watched first | Opens the series |
| Not watched yet | Films with a file they never watched or started, and series with files they never started | Shuffled once a day per person (the same all day, new the next day) | A film plays; a series opens |
| Watch again | Films they watched more than 30 days ago whose file is still here | Watched longest ago first | Plays it |
| One row per library | The titles of that library with a file (music libraries left out) | Newest file first | A film plays; a series opens |
| On the way | What they asked for that is wanted or downloading | Downloading first, then the newest request | Opens the title; says "Downloading" or "3 episodes being looked for" |

Up to 20 or 30 tiles a row (40 for a library).

**Left out, and why:**

- *Watch again for series.* A series watched to the end often has its files removed after watching
  (just in time), so the row would be mostly tiles that cannot play.
- *Because you watched / similar titles.* It needs recommendations, which belong to Discover (TMDB),
  not to what is on disk.
- *Favourites and ratings.* There are no per-person ratings yet.
- *Collections (a film series).* A later row: the data is in TMDB collections, the page exists.
- *Trending on the server (what others watch).* Left out to keep what each person watches private.

## The Play button of a series

At the top of a series page, like a film's, and on each season's header (a season has no page of
its own; its button keeps to that season). `GET /api/v1/play/titles/{id}/play[?season=N]`.

| The person | The button |
|---|---|
| Stopped part way in the episode they touched last | **Continue S2 E4 from 12:30** |
| Watched episodes, the next one is here | **Play S2 E5** (the one after the furthest watched) |
| Has not started the series | **Play S1 E1** (the first aired episode) |
| Watched every episode there is | **Play S1 E1 again** |
| The next one has no file | A button that is off and says why: **S2 E5 · Not downloaded yet**, **· Downloading**, **· Airs Jun 14** |

A film's Play button says **Continue from 1:02:10** when there is a resume point.

## Libraries left out of "All libraries"

Each person can switch a library they see out of "All libraries" and the home (My settings,
Libraries; an admin can set it for a user under Settings, Users, Edit). The library still opens when
chosen on the Library page, where a line says which are left out, with "Show them too".

| Row | A left-out library |
|---|---|
| Continue watching, Next up, New episodes, Shows you started, On the way | **Kept**: these are what the person is watching or asked for themself |
| Recently added, Not watched yet, Watch again, the library's own row | Left out |

The server's other home (requests, Recently added) leaves it out as well. Discover's "in the
library" marks are unchanged: they say whether a title is here, which stays true.
