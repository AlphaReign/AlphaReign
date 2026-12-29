**A pre-release for testing.** It is not offered to anyone on 0.1.14, and the `latest` image does not move. Image: `ghcr.io/alphareign/alphareign:v0.2.0-pre.14` (also `:pre`).

The database moves from schema 67 to 69. AlphaReign copies the database to `alphareign.v67.bak` first. Going back needs that copy: see the end.

## When playing fails, it goes on by itself

- When a film or episode does not play in the web player, AlphaReign takes the next way at once: the file repackaged, a finished version, another file, converted, or a smaller picture when the line is too slow. The last picture stays until the next way plays, and a short sentence says what happened.
- Each way is tried once. When none is left, one sentence says so, with "Try again".
- What a device could not play is remembered for that file. The next time it starts with the way that worked, until the file, the app or AlphaReign changes.
- When the server cannot be reached, the player tries again after 1, 3 and 10 seconds.
- The log has one line for each failure, with what was taken instead.
- An app needs a build that knows this. Older ones go on as before.

## Skipping recap, intro, credits and preview

- The web player offers a button, such as "Skip intro". While the credits run, "Up next" shows the next episode.
- Each person chooses for each part: never, ask or always. It begins with ask. The choice is on My settings and in the player's menu. "Always" skips by itself and shows "Go back" for some seconds.
- The parts come from the names of the chapters in the file. Where these say nothing, AlphaReign listens at night, from 1:00 to 5:59, to the beginning and end of the episodes of a season and finds what sounds the same. It takes one episode at a time, at the lowest priority, and stops while somebody watches. Nothing leaves your server for this. The hours, and a switch to turn it off, are in Settings, Streaming.
- Listening was tested with made episodes only, not yet with real ones. A mark can be missing or in the wrong place. How much work it is for a small NAS is not measured yet.
- **A service on the internet, TheIntroDB, can be asked too. It is off, and nothing is sent to it unless an admin switches it on.** Its terms of use are not known to us, so look at them before you do. It would learn which films and episodes you have, how long they are, and the address of your internet connection.

## HLG films on Intel graphics chips

- HLG films looked pale where the chip has no way to change their colours. AlphaReign now makes the colours stronger on the chip, and finds the right strength when it starts. Green stays a little weaker than it should be.
- Where that is not good or fast enough, the first person still sees the film pale. A version for ordinary screens is then made while nobody watches, and used from then on. This can be switched off in Settings, Streaming.

## Faster on a busy disk

- Small writes to the database wait less often while a download keeps the disk busy.

## Going back to pre.13

pre.13 does not open the newer database: it says so, stops, and changes nothing. To go back:

1. Stop AlphaReign.
2. In the data folder, move `alphareign.db` away, and `alphareign.db-wal` and `alphareign.db-shm` if they are there.
3. Copy `alphareign.v67.bak` to `alphareign.db`.
4. Start the image `v0.2.0-pre.13`.

What was changed or watched after the update is then missing.
