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

## Libraries left out of "All libraries", and the library selector

Each person can switch a library they see out of "All libraries" and the home (My settings,
Libraries; an admin can set it for a user under Settings, Users, Edit).

Both homes (the watch home and the server home) and the Library page have the same selector:
**All libraries** (the default) and one button per library the person may see. A switched-off
library has a crossed-out eye.

- On **All libraries**, a switched-off library adds nothing to any row: not Continue watching, Next
  up, New episodes, Shows you started or On the way either (the owner's decision, 2026-12-12).
- With **one library chosen** (a switched-off one too), every row keeps to that library.
- The choice is kept **for the person**, in their account's preferences, and is the same on both
  homes and the Library page: it follows them to every device, as their other choices do, and a
  shared account (a family TV) still opens where it was left. An address that names a library
  (`/library?library=…`) wins over it.
- A user never sees a library they may not see in the selector, and the server refuses one (404).

Discover's "in the library" marks are unchanged: they say whether a title is here, which stays true.

## What a tile does

Like the players people know, each tile gives two plain ways and a menu, and nothing needs hovering
(touch screens have no hover):

- **The picture** plays, or resumes where the person stopped. A round play mark in its corner is
  always shown when there is something to play. A tile with nothing to play opens the title.
- **The name under it** opens the title's page. For an episode that is the series page with the
  episode's season open, the episode in view and marked (`/titles/{id}?episode={itemId}`).
- **The round "⋯" button** (top right of the picture; a button, so a tap, a click, Tab and Enter
  all open it) has: Resume from 12:30 (or Play), Play from the start, Go to series (S1 E2) / Go to
  movie, Mark watched, and Remove from Continue watching (clears the resume point).

On the title page the same things are at hand: a film has Continue from …, Play from the start,
Remove from Continue watching and Mark watched / not watched (for this person); a series has
Continue S1 E2 from … with Remove from Continue watching beside it, and per episode the play and
watched buttons as before. `DELETE /api/v1/play/positions/{itemId}` clears a resume point.
