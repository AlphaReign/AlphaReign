**A pre-release for testing.** It is not offered to anyone on 0.1.14, and the `latest` image does not move. Image: `ghcr.io/alphareign/alphareign:v0.2.0-pre.12` (also `:pre`).

The database moves from schema 65 to 66. AlphaReign copies the database to `alphareign.v65.bak` first. Going back needs that copy: see the end.

**Every rule for unwanted files is off after the update.** Nothing is searched for, converted or replaced by them until you switch one on.

## Rules for unwanted files

Settings, Quality, "Unwanted files". A rule looks at every file that is downloaded from now on.

- A rule can only mark a file, make a version of it that plays, or look for another release.
- Two are ready to switch on: "Dolby Vision 5" and "Much too short". You can add your own.
- When another release is looked for, the old file stays until the new one is there and was read to its end without an error. After three releases that were no better it stops and says so.
- Is there no release of an episode alone, a season pack may bring it. Only the episodes a rule met are taken from the pack; the others stay as they are.
- Files that are there already are only counted and listed, until you start with them.
- "Keep it anyway" wins over every rule, and so does a release you chose by hand. The rules can be switched off for a title. A title's page says what they did with its files.

## Watching

- HDR films converted by an Intel graphics chip come closer to the right brightness. AlphaReign now also finds it on chips that do not treat every grey step alike, and measures films without light data by themselves.

## Plex, Jellyfin and Emby

- Kept versions and replaced files are hidden from them, so that a film does not show twice.

## Children's profiles

- A child who downloads a season gets the episodes that are there, instead of a refusal because one is missing. The server says which are left out; the app shows that in a later build.

## Going back to pre.11

pre.11 does not open the newer database: it says so, stops, and changes nothing. To go back:

1. Stop AlphaReign.
2. In the data folder, move `alphareign.db` away, and `alphareign.db-wal` and `alphareign.db-shm` if they are there.
3. Copy `alphareign.v65.bak` to `alphareign.db`.
4. Start the image `v0.2.0-pre.11`.

What was changed or watched after the update is then missing. If a rule replaced a file meanwhile, the old database does not know the new one until the library is scanned.
