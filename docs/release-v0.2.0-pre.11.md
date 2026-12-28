**A pre-release for testing.** It is not offered to anyone on 0.1.14, and the `latest` image does not move. Image: `ghcr.io/alphareign/alphareign:v0.2.0-pre.11` (also `:pre`).

The database moves from schema 62 to 65. AlphaReign copies the database to `alphareign.v62.bak` first. Devices stay signed in, and downloads stay.

**Nothing is converted by itself after the update.** That begins only when you choose a profile for a library or a title.

## Converted versions, kept beside the original

- A profile says what a converted file looks like. Two are there: "For iPhone, iPad and Mac" (plays without converting while you watch) and "Smaller library". You can make your own.
- Choose one for a library or a title. New files are then converted by themselves. Files that are there already wait for "Convert existing files", which shows count, hours and space first. After the first five it stops, so that you can look at them.
- The work is done while nobody watches, one file at a time.
- **The original is never changed or deleted.** Versions need extra space.
- Before a version is used, its picture is compared with the original at up to 20 places.
- "For iPhone, iPad and Mac" does not make files larger than the original where that can be avoided. If it cannot, the version says so.
- Every device gets the file that suits it. A version that does not play on a device is left out there.

## Downloads for phones and tablets

- A download is now the version kept for that kind of device, for films, seasons and rules. Who wants the original chooses "Original".
- The server tells the app which downloads a person may no longer have, and why. A folder that is out of reach for a moment, or a deleted library, is never taken for a library that was taken away.
- What was watched offline is kept, also when the library was taken away meanwhile. It shows again when the library comes back.

## Watching

- HDR films converted by an Intel graphics chip were much too dark. They are now close to the right brightness.

## Import files

- "Create folders" on a title makes its folder and its season folders, with the names an import gives them, ready to drop files in. Each folder's path is shown, with Copy.

## The app

Build 11 goes on working. Older builds get the kept version for downloads too. The reasons for downloads that were taken away show in a later build.

## Going back to pre.10

pre.10 does not open the newer database: it says so, stops, and changes nothing. To go back:

1. Stop AlphaReign.
2. In the data folder, move `alphareign.db` away, and `alphareign.db-wal` and `alphareign.db-shm` if they are there.
3. Copy `alphareign.v62.bak` to `alphareign.db`.
4. If anything was converted: delete the folder `.alphareign-versions` in each library. pre.10 does not know it, and a library scan could take the files in it for films. The originals are not in it.
5. Start the image `v0.2.0-pre.10`.

What was changed or watched after the update is then missing. Films and series on the disk are not touched.

If you update again later, the new copy is called `alphareign.v62.2.bak`.
