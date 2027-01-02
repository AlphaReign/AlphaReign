# The admin's pages in an app

Status: **built**, from 0.2.0-pre.20 on. Everything an admin does in the web app can be done in an app, over the
same routes. This page says which, in the order the apps build them. The watching side is in [api.md](api.md).

Every path here is under `/api/v1`. A route marked **(anyone)** answers everybody who is signed in, and gives an admin more; **all
others are for an admin only**. A test reads this page and fails when a route for admins is missing here, or is one and does not say so.
Times are seconds since 1970 in UTC, sizes are bytes, a field that is not known is `null`. Fields are added and never renamed: an app
passes over a field or a word (a `state`, a `kind`) it does not know, and shows it as plain text or not at all.

## For all of it

**Who.** The device token the app has already (`Authorization: Bearer <token>`) is enough: there is no second sign-in. The app shows
these pages when `GET /auth/me` (anyone) has their names in `capabilities`. They are given **only to an admin, and not in a child's
profile**, so an app needs no check of its own:

| Name | Part |
|---|---|
| `admin_requests` | Approvals, and problems people reported |
| `admin_activity` | Downloads, who watches, blocklist, history, health |
| `admin_missing` | What is looked for and not there |
| `admin_releases` | A title's releases and files by hand |
| `admin_night_search` | The search of the night, and putting files back |
| `admin_settings` | All settings, backups |
| `admin_libraries` | Libraries, quality profiles, custom formats |
| `admin_titles` | Adding, moving and removing titles, and their own choices |
| `admin_people` | Accounts and devices |
| `admin_rules` | Conversion, versions, preview pictures, file rules |
| `admin_connections` | Indexers, Usenet servers, media servers, notifications |
| `admin_import` | Import from other apps |

**Safety.**

- The role is checked on every route, each time, from the database: an admin who becomes a user gets 403 with the next call.
- A child's profile gets 403 `child_profile` on all of them, also when the account it is under is an admin's. To leave it the PIN is needed.
- A lost phone: `DELETE /auth/devices/{id}` (anyone), from any device of the admin. Its token stops, what plays on it ends, and its event stream
  closes, all at once. The same happens when the account is switched off or gets a new password.
- Nothing asks again on the server. The app asks before what cannot be taken back; those routes are marked **asks first**.
- No secret comes back, ever: a key or password that is set is shown as `********` or as `hasPassword`, `hasApiKey`. A password inside an address
  too: `http://name:********@host:port`. Sent back like that, it stays; with another scheme, host or port it is 400, and the person types it again. The one exception
  is a new API key, once, in the answer that makes it.

**Errors** are `{"error": {"code", "message"}}`; `message` is a sentence to show as it is.

| Status | `code` | Means |
|---|---|---|
| 400 | `bad_request` | It cannot be done; the message says why |
| 401 | `unauthorized` | Signed out: sign in again |
| 403 | `forbidden` | Not an admin (any more): ask `GET /auth/me` (anyone) again and take the pages away |
| 403 | `child_profile` | A child's profile |
| 404 | `not_found` | It is gone: load the list again |
| 409 | `conflict`, `not_configured`, `limit_reached` | It clashes with something there, a part is not filled in yet, or a limit is reached |
| 502 | `upstream` | Another server (an indexer, TMDB) did not answer |
| 500 | `internal` | Ours; details are in the log |

A body that is not what the route takes (a field missing, a word for a number) is a 400, 415 or 422 **with plain text**, not JSON: a mistake
in the app, so a general sentence is enough there.

**What changes meanwhile: `GET /events` (anyone).** One stream of server-sent events, with the same token. Each message is
`data: {"type", "data"}`. Keep it open while the app is in front, close it in the background. Load a list when its page opens, then again
when one of its events comes: gather events for about 1.5 seconds and load once. **No page asks again on a clock, except** those
named below. A comment line comes every 20 seconds; nothing for 60 seconds means the line is dead. When the stream opens again after
a break, load what is shown again.

| `type` | `data` | Load again |
|---|---|---|
| `hello` | `version` | The first message. Another version than before: load everything |
| `resync` | | Messages were lost: load what is shown |
| `requests` | sometimes `id` | Approvals, requests |
| `problems`, `notices` | | Reports; the person's messages |
| `downloads` | with `doneBytes`: `id`, `doneBytes`, `speed`, each second for each that runs. Without: something began, ended or changed state | With `doneBytes`: **change that row, load nothing**. Without: downloads and their summary |
| `playback` | `sessionId`, `state` | Who watches |
| `blocklist`, `history` | | Blocklist; history and missing |
| `titles` | sometimes `id` | Titles, missing, a title's releases and files |
| `night_search` | | Night search |
| `settings` | `key` | Settings; downloads, for `downloads.paused` |
| `libraries`, `quality-profiles`, `custom-formats` | | The same |
| `indexers`, `usenet-servers`, `media-servers`, `notifications` | | The same |
| `users` | | People, devices, `GET /auth/me` (anyone) |
| `versions`, `file_rules` | | Conversion; rules and their cases |
| `takeover` | | Section 12, without `GET /takeover-go/check`: an import, a list or a Go began, went on, ended or was undone, or an app was connected. Ask the check again only when one of them ended |
| `job` | | Jobs |

`requests`, `problems`, `notices`, `history`, `versions`, `notifications` and `takeover` come for every change, whoever made it, at most twice a second.
What needs a clock, and only while it is in front: **how far somebody has watched** (`GET /play/sessions` (anyone), every 5 seconds), **how far a
conversion, a scan or an import is** while one runs (`GET /versions`, `GET /libraries/{id}/scan`, `GET /takeover/{id}`, every 3 seconds) and **health**
(when the page opens, and each minute).

## 1. Approvals: `admin_requests`

| Call | Answer |
|---|---|
| `GET /requests/pending` (anyone) | `{"requests": [...]}`, oldest first: `id`, `userId`, `username`, `titleId`, `titleName`, `year`, `kind`, `posterPath`, `createdAt`, `episodes` (`["S01E04"]`, or null when all of it is asked for). An admin gets everybody's, others their own |
| `POST /requests/{id}/approve` | `{"request"}`. The search begins by itself. 400 when it does not wait any more: somebody else was quicker, load the list |
| `POST /requests/{id}/decline` | `{"ok": true}`. The person is told. 400 as above |
| `GET /requests` (anyone) | With `?all=true` an admin gets everybody's that run: `id`, `userId`, `username`, `titleId`, `titleName`, `state`, `createdAt`, `keepAhead`, `seasons`, `fromDate`, `specials`, `onlyItems`, `itemIds` |
| `DELETE /requests/{id}` (anyone) | Take one back: one's own, or for an admin anybody's. Files stay |
| `DELETE /titles/{id}/requests` (anyone) | All open ones of a title, for an admin everybody's: `{"cancelled"}` |
| `PUT /requests/{id}/scope` (anyone) | `{"seasons", "onlyNew", "specials"}` of a series: `{"request"}` |
| `PUT /requests/{id}` (anyone) | `{"keepAhead"}`, null for the library's number: `{"request"}` |

`posterPath` is loaded as everywhere: `/api/v1/images/tmdb/w185<posterPath>`.

**Problems.** `GET /problems` (anyone): `{"problems": [...]}`, for an admin the open ones of everybody: `id`, `userId`, `username`, `itemId`,
`titleId`, `itemName`, `kind` (`video`, `audio`, `subtitles`, `other`), `note` (the person's words), `at`, `state`, `resolution`.
`PUT /problems/{id}/resolve` with `{"action"}` gives the `problem` as it is then. It answers all open reports on the same film or episode and tells those who reported:

| `action` | Does |
|---|---|
| `replace` | Keeps that release off and looks for another. From 0.2.0-pre.23 on nothing is deleted: the file stays until the new one is in its place, and is kept for 30 days then. The answer's `resolution` says so, and the `stateDetail` of the movie or episode how far it is. Before that version the file was deleted at once, so an app **asks first** there |
| `subtitles` | Takes the fetched subtitles away and looks for others |
| `close` | Nothing else |

400 "That report is closed already." when somebody was quicker.

## 2. Activity: `admin_activity`

**Downloads.** `GET /downloads`: `{"downloads": [...]}`, 100 at most: `id`, `itemId`, `titleId`, `titleName`, `name` (the release),
`protocol` (`usenet`, `torrent`), `state`, `totalBytes`, `doneBytes`, `speed` (bytes a second, or null), `error`, `createdAt`, `startedAt`,
`finishedAt`, `seeding`, `uploadedBytes`. `state`: `queued`, `downloading`, `verifying`, `repairing`, `unpacking`, `importing`, `paused`; over are
`imported`, `failed`, `cancelled`. `GET /downloads/summary`: `{"summary"}` over all of them, not only the 100: `steps` (how many in each
state), `waiting`, `waitingBytes`, `usenetWaitingBytes`, `usenetBytesASecond`, `usenetSecondsLeft` (a rough time; null when unknown).

| Call | What |
|---|---|
| `POST /downloads/{id}/cancel` | **Asks first.** `{"ok"}`. Stops it; its film or episode is looked for again, and the release stays allowed. 400 "That download is over already.", and nothing is changed |
| `POST /downloads/{id}/next` | `{"ok"}`. In front of the others that wait. 400 "That download is not waiting any more." |
| `POST /downloads/pause` | `{"paused": true, "minutes": 60}`: `{"paused", "until"}`. Without `minutes` (1 to 10,080) until it is taken away. Whether it is paused now: the setting `downloads.paused` |

**Who watches.** `GET /play/sessions` (anyone): `{"sessions": [...], "load"}`; an admin gets everybody's: `sessionId`, `userName`, `title`, `titleId`,
`season`, `episode`, `episodeName`, `position`, `duration`, `method` (`direct`, `remux`, `transcode`), `reasons`, `hardware`, `counters`. An admin ends
one with `DELETE /play/sessions/{id}` (anyone): 204. What was watched: `GET /play/history` (anyone), in [api.md](api.md).

**Blocklist**: releases that are not taken again. `GET /blocklist`: `{"blocklist": [...]}`, 200 at most, newest first: `id`, `releaseTitle`, `reason`,
`reasonKind` (the reason without details, to group by), `at`, `until` (null: for good), `protocol`, `titleId`, `titleName`.
`DELETE /blocklist/{id}` allows one again. `POST /blocklist/clear` (**asks first**) takes `{"ids"}`, `{"protocol"}`, `{"reason": <reasonKind>}` or
`{"all": true}`; what is given must all fit: `{"removed"}`.

**History.** `GET /history`: `{"history": [...]}`, the last 200: `id`, `at`, `kind`, `titleId`, `titleName`, `username`, `message` (to show as it is).

**Health.** `GET /system/health`: `{"problems": [...]}`, empty when all is well: `level` (`error`: something does not work; `warning`: it needs a look;
`info`: it works and could be better, such as an ffmpeg that cannot do everything), `message`, `fix` (what to do), `settingsTab` (the `id` of a section of the settings, or empty), `link` (a page of the web app; an app that has no such page shows only the text).
`GET /system/status` (anyone): `version`, `uptimeSeconds`, `databaseBytes`, `diskFreeBytes`, `diskTotalBytes`, `os`, `arch`; `dataDir` and `mediaDir` only for an
admin. `GET /jobs`: `{"jobs", "schedules"}`, the work in the background, for whoever wants to look closely.

## 3. Missing: `admin_missing`

`GET /missing`: `{"items": [...]}`, 500 at most, the longest wait first: `itemId`, `kind`, `season`, `episode`, `name`, `state` (`wanted`: it is looked for;
`unavailable`: nothing was found, it is tried again later), `detail` (why, to show as it is), `since`, `titleId`, `titleName`, `posterPath`.
From here one goes to the releases of an item, or searches at once:

| Call | What |
|---|---|
| `POST /items/{id}/search` | `{"jobId", "searching"}`. `searching` 0: it has a file or a download already |
| `POST /titles/{id}/search` | `{}`, or `{"season": 2}`: all that is out and not there: `{"ok", "searching"}` (how many) |

The outcome comes with `titles`, `history` and `downloads`.

## 4. Releases and files by hand: `admin_releases`

`GET /items/{id}/releases`: `{"releases": [...]}`, what was found last, best first. It asks nobody, so show it at once.
`POST /items/{id}/releases/refresh` asks the indexers now and takes nothing: `{"found", "releases"}`. It takes as long as the
slowest of them: show that it works, and give the call more time than others. 502 when no indexer answered.

A release: `id`, `title`, `indexerName`, `protocol`, `sizeBytes`, `publishedAt`, `quality`, `releaseGroup`, `score`, `formatScore`, `formats`,
`preferred` (the library's wishes it meets), `pack` (more than one episode), `seeders`, `freeleech`, `infoUrl`, `grabbedAt`, `behind` (from 0.2.0-pre.23 on: why it stands behind others that may be taken too, a sentence, or null), `codec`, `languages`, `dub` (below), `rejectedReason` (why it
would not be taken by itself; null: it would. From 0.2.0-pre.24 on also as long as a release rests after it failed) and `otherEpisode` (it is for another episode: leave it out, or show it last).

From 0.2.0-pre.24 on a release also has what its **name** says, so an app need not read it. Nobody looked into the file, and a name that says nothing is no proof:

- `codec`: `h264`, `h265`, `av1`, `older` (such as MPEG-2 or Xvid), or null when the name does not say it.
- `languages`: the languages of the sound it names, as codes of two letters (`["it", "en"]`). Empty when it names none. Those of subtitles are not in it.
- `dub`: `both` (the original sound and the dub that counts here: in a language of the setting *Languages of releases*, or in one the name does not say; `German.DL` in a library that takes English is null, with `["de"]`), `only` (it says that it is dubbed; the original may be gone), or null. `both` may come with empty `languages`.

For an album they are null and empty.

`POST /releases/{id}/grab` takes one, also against `rejectedReason`: `{"outcome": {"outcome": "grabbed", "downloadId", "releaseTitle"}}`. **Asks first** when there
is a file already: it is replaced when the new one is here. 400, with the reason to show: one is downloading already (stop it first),
the file was watched and is about to go, or the title came with an import and is left alone.

| Call | What |
|---|---|
| `DELETE /items/{id}/file?searchAgain=false&block=false` | **Asks first.** Deletes the file of a movie or episode. `searchAgain`: look for another at once; `block`: keep that release off; both false when left out. `{"ok", "freedBytes"}` |
| `POST /titles/{id}/files/delete` | **Asks first.** `{"searchAgain", "block"}` and, for one season, `"season"`: `{"ok", "files", "freedBytes"}` |
| `POST /items/{id}/subtitles` | Look for subtitles now: `{"jobId"}`. 409 when they are not set up |
| `POST /items/{id}/subtitles/wrong` | Take the fetched ones away, never those again, look for others: `{"removed"}` |

**Files somebody copied in.** `GET /titles/{id}/import-files`: `{"scan": {"folder", "folders", "titleFolders", "files"}}`; a file: `path`, `name`, `sizeBytes`, `quality`,
`unreadable` (why it cannot be played, or null), `guess` (the `itemId`s it seems to hold), `how`, `note`, `subtitles`. `POST /titles/{id}/import-files` with
`{"files": [{"path", "itemIds", "replace"}], "stopDownloads"}`: `{"outcomes": [{"path", "imported", "message", "placedAs"}]}`.
`POST /titles/{id}/import-folders` makes the folders to copy to: `{"made", "titleFolders"}`.

**Names of files.** `GET /titles/{id}/rename` shows what would change: `{"plan": {"titleId", "titleName", "steps": [{"kind", "from", "to", "problem"}]}}`;
`POST /titles/{id}/rename` does it (**asks first**): `{"report": {"done", "skipped"}}`. For a library: `GET /libraries/{id}/rename` (`{"plans"}`) and
`POST /libraries/{id}/rename`. What ffprobe read in a file: `GET /play/files/{id}/facts`; `POST /play/files/{id}/facts` reads it again.

## 5. Night search: `admin_night_search`

`GET /night-search`, or `?run=<id>` for an earlier night: `enabled`, `hour`, `run` (the night shown, null before the first), `nights`, `items`, `kept`.

- A night: `id`, `startedAt`, `finishedAt`, `ended` (null while it goes on; `done`, `time`, `limits`, `indexers`), `planned`, `looked`, `found`, `notReached`,
  `failed` (how many of its downloads failed), `most` (how many better files it could bring; null when it did not come to one) and `mostWhy` (what that
  followed from: `files` the setting, `room` the free room on the disk, `time` the hours left). The last three are there from 0.2.0-pre.21 on.
  A night that is over can go on, `finishedAt` is null again then: one of its downloads failed.
- An item: `itemId`, `titleId`, `titleName`, `kind`, `season`, `episode`, `name`, `why` (`missing`, `dub`, `words`, `quality`, `group`; from 0.2.0-pre.23 on `codec`: the dub is there in AV1, and `reported`: somebody reported the file; show a word you do not know as it is), `state` (`planned`,
  `nothing`, `skipped`, `not_reached`, `coming`, `here`, `refused`), `detail` (why; from 0.2.0-pre.23 on also why a release was taken that is `coming` or `here`), `release`, `goodEnough`, `failed` (from 0.2.0-pre.21 on: `[{"release", "why"}]`, what was taken for it before in this night and
  failed; `release` is what came instead).
- A kept file, the old one of something that was replaced: `mediaFileId`, `itemId`, `titleId`, `titleName`, `kind`, `season`, `episode`, `name`, `release` (the old
  one), `present` (the one there now), `sizeBytes`, `replacedAt`, `until` (deleted after this; **null** while the takeover of its library is not done: then it stays, and 30 days more), `goodEnough`, `newer` (the old one was put back and this is the new one).

| Call | What |
|---|---|
| `POST /night-search` | Begin now: `{"started"}`, false when one goes on |
| `POST /night-search/put-back` | **Asks first.** `{"titleId"}` for all old files of a title, or with `"itemId"` for one: `{"putBack", "failed": [{"itemId", "why"}], "undone"}`. With `itemId` a second call takes it back (`undone` true). 400 when none is kept or somebody is watching it. Another field is refused |
| `PUT /items/{id}/good-enough` | Look for nothing better for it: `{"goodEnough"}` |
| `DELETE /items/{id}/good-enough` | Look again |

## 6. Settings: `admin_settings`

`GET /settings`: `{"sections": [...], "settings": [...]}`. **An app draws the pages from this and knows no setting by name**, so new ones appear
in an app that is older than they are.

A section: `id`, `name`, `groups` (`name`, `help`, `test`), in the order to show. A setting belongs to the group with the name in its `group`; settings come in
their order. A section without groups has only things with routes of their own (chapters 7 to 11): an app without such a page leaves it out.

| Field of a setting | Means |
|---|---|
| `key` | Its name for the server |
| `label`, `help` | To show |
| `kind` | `bool`, `int`, `text`, `secret` |
| `value`, `default` | Of that kind. A secret is `********` when it is set and empty when not |
| `min`, `max` | For `int`, or null |
| `section` | The `id` of the section it is shown in: the one that has its `group` (from 0.2.0-pre.24 on) |
| `format` | How it is written, or null: `hour` (0 to 23), `port`, `path` (a folder or file on the server), `address`, `list` (words with commas between), `lines` (one on each line) |
| `choices` | `[{"value", "label"}]` or null. One of them; with `format` `list` any number of them, joined with commas |
| `advanced` | Only behind "Show advanced" |
| `restart` | It counts after the server was started again: say so when it was changed |
| `fixedBy` | Set where the server was started, by this variable: show it, it cannot be changed here. Else null |
| `note` | One more sentence for now, or null |
| `action` | Null, or `{"label", "method", "path"}`: it is not typed but made by this call. Show a button |

`PUT /settings/{key}` with `{"value"}` stores one: the same answer as `GET`, so draw again from it. 400 with the reason to show when the value is not right, 404 for
an unknown key. There is no "save all": store each one when it is left. An empty text clears a secret; `********` sent back leaves it.

`test` of a group is an action too: send `{}` to `path`, show `message`; 400 or 502 with the reason. They try **what is saved**. There are now
`POST /tmdb/test`, `POST /subtitles/test` and `POST /anidb/test`. `POST /settings/api-key` (**asks first**: the old one stops) gives `{"apiKey"}`, the only time it is seen.

For a `path`: `GET /system/folders?path=`: `path`, `parent`, `exists`, `folders` (`name`, `path`), `freeBytes`. An empty `path` begins at the home folder.

**Backups of the database.** `GET /system/backups`: `{"backups": [{"name", "sizeBytes", "at"}], "folder"}`. `POST /system/backups` makes one. `GET /system/backups/{name}` is the
file. It holds every key and password hash: an app does not fetch it. **What the server can convert with**: `GET /play/capabilities`; `POST /play/capabilities` tests again.

## 7. Libraries: `admin_libraries`

`GET /libraries` (anyone), for an admin with `?order=default` in the server's order. Beside what api.md says: `folder`, `retention` (`keep`, `jit`), `keepAhead`, `bySeason`,
`qualityProfileId`, `titleCount`, `isDefault`, `preferences`, `required`, `forbidden`, `sameGroup`, `seasonFolders`, `indexers`, `indexersOnly`, `subtitleLanguages`,
`typeSettings`. Each change answers `{"library"}`, unless it says otherwise.

| Call | Body |
|---|---|
| `POST /libraries` | `name`, `kind`, `retention`, `qualityProfileId`; may have `folder`, `keepAhead`, `seasonFolders`, `bySeason`, `makeDefault`, `typeSettings` |
| `PUT /libraries/{id}` | `retention`, `keepAhead`, `qualityProfileId` |
| `PUT /libraries/{id}/name` | `name` |
| `PUT /libraries/{id}/default` | None: requests that name no library go here |
| `PUT /libraries/{id}/preferences` | `preferences`, `required`, `forbidden`, `sameGroup` |
| `PUT /libraries/{id}/indexers` | `indexers` (ids, best first), `indexersOnly` |
| `PUT /libraries/{id}/by-season` | `bySeason` |
| `PUT /libraries/{id}/season-folders` | `seasonFolders` |
| `PUT /libraries/{id}/subtitle-languages` | `languages`, null for the setting |
| `PUT /libraries/{id}/type-settings` | All of the library's `typeSettings`, with what changes. One that is left out goes back to its `default`. Which a kind has and what they may be: below |
| `PUT /libraries/{id}/convert` | Only `{"convert": null}`, to end the old way of converting. Use chapter 10 |
| `PUT /libraries/order` | `ids`: `{"libraries"}` |
| `DELETE /libraries/{id}?withTitles=false` | **Asks first.** `{"ok"}`. 400 while it holds titles, except with `withTitles=true`: they go out of the catalogue, and their files stay on disk |
| `POST /libraries/{id}/scan` | Look for files that are new or gone: `{"jobId"}` |
| `GET /libraries/{id}/scan` | `{"scan"}`, null before the first: `state`, `report` (`files`, `known`, `added`, `unmatched`), `error`, `finishedAt` |
| `POST /libraries/{id}/assign` | `path`, `itemId`: say what an `unmatched` file is |

**Type settings.** `GET /libraries/type-settings` (from 0.2.0-pre.24 on) says what an app may offer: `{"typeSettings": {"movie": [...], "series": [...], "anime": [...], "music": [...]}}`, in the order to show.
Each is written like a setting (chapter 6): `key`, `label`, `help`, `kind`, `min`, `max`, `format`, `choices`, `default`; and `setting`: the `key` of the setting for the whole app that counts while this is null. Where `setting` is null, null is not
allowed. What is outside of `min`, `max` and `choices` is a 400 with the reason.

| Kind | `key` | May be |
|---|---|---|
| `anime` | `dualAudio` | `any`, `prefer`, `require` |
| `anime` | `anidb`, `absoluteNumbers` | true or false |
| `movie` | `searchAfterDays` | 0 to 365, or null |
| `movie`, `series`, `anime` | `maxGb` | 0 (no limit) to 1000, or null |
| `music` | `albumKinds` | Some of `choices`, joined with commas, or null |
| `music` | `checkComplete`, `writeTags` | true, false or null |

**From `keep` to `jit`** (`retention`) **asks first**: how many titles it has (`titleCount`), and that a file is then deleted from the disk after everyone who asked for it has watched it, which can also count for files watched before.

**Quality profiles.** `GET /quality-profiles` (anyone): `{"qualityProfiles", "qualities"}` (all there are). `POST /quality-profiles`, `PUT /quality-profiles/{id}`: `name`, `qualities`,
`cutoff`, `upgradesAllowed`, `minFormatScore`, `formatScores`. `DELETE /quality-profiles/{id}`: 400 while a library or a title uses it.

**Custom formats.** `GET /custom-formats`, `POST /custom-formats`, `PUT /custom-formats/{id}`, `DELETE /custom-formats/{id}`: `name`, `conditions` (`kind`, `value`, `minGb`, `maxGb`, `negate`,
`required`). `POST /custom-formats/explain` with `{"name", "sizeGb"}` says what the server reads in the name of a release.

## 8. Titles: `admin_titles`

| Call | What |
|---|---|
| `POST /titles` | `tmdbId`, `kind`, `libraryId`: add without asking for anything: `{"title"}` |
| `POST /titles/{id}/refresh` | Load its data again: `{"title", "added"}` |
| `PUT /titles/{id}/library` | `libraryId`: move it with its files: `{"title", "moved"}`. Can take long |
| `PUT /titles/{id}/retention` | `retention`, null for the library's |
| `PUT /titles/{id}/quality-profile` | `qualityProfileId`, null for the library's |
| `PUT /titles/{id}/preferences` | `preferences`, `required`, `forbidden` |
| `DELETE /titles/{id}` | **Asks first, in clear words: the files are deleted too.** `{"ok", "freedBytes"}` |

`handsOff` in `GET /titles/{id}` (anyone): `title` or `files` when it came with an import and is left alone. What would change it gives 400 with the reason.

## 9. People: `admin_people`

`GET /users`: `{"users": [...]}`: `id`, `username`, `displayName`, `avatar`, `role`, `disabled`, `titleLimit`, `createdAt`, `lastSeenAt`, `hasPassword`, `activeTitles`, `linkedAccounts`,
`allLibraries`, `libraries`, `hiddenLibraries`, `remoteMaxMbps`. Each change answers the same list.

| Call | What |
|---|---|
| `POST /users` | `username`, `password` (10 characters or more), `role` |
| `PUT /users/{id}` | Only what changes: `role`, `disabled`, `password`, `titleLimit` (0: the setting), `allLibraries`, `libraries`, `hiddenLibraries`, `remoteMaxMbps` (0: no limit, -1: the setting). `disabled` and a new `password` sign the person out everywhere. 409 for the only admin |
| `DELETE /users/{id}` | **Asks first.** Also ends what they asked for. 409 for oneself and for the only admin |
| `GET /auth/devices` (anyone) | `{"devices": [...]}`, for an admin everybody's: `id`, `name`, `username`, `mine`, `createdAt`, `lastUsedAt`, `current` (from 0.2.0-pre.24 on: it is the one that asks. In a browser none is) |
| `DELETE /auth/devices/{id}` (anyone) | Sign one out at once. **Asks first**, above all for the device in hand |

A child's profiles belong to the account they are under: only that person changes them (api.md, Profiles), not another admin.

## 10. Conversion, versions and rules: `admin_rules`

What they are for: [file-rules.md](file-rules.md). The fields are in [api.md](api.md), at "Conversion profiles and versions" and "Rules for unwanted files".

- Activity: `GET /versions` (`paused`, `waitsFor`, `making`, `progress`, `waiting`, `ready`, `left`, `failed`, `counts`, `toLookAt`), `PUT /versions/paused` (`{"paused"}`),
  `DELETE /versions/{id}` (**asks first**; the original stays), `POST /versions/{id}/retry`.
- Profiles: `GET /conversion-profiles`, `POST /conversion-profiles`, `PUT /conversion-profiles/{id}`, `DELETE /conversion-profiles/{id}`; their files:
  `GET /conversion-profiles/{id}/estimate`, `POST /conversion-profiles/{id}/estimate`, `POST /conversion-profiles/{id}/again`, `POST /conversion-profiles/{id}/go-on`,
  `DELETE /conversion-profiles/{id}/waiting`.
- For a library: `GET /libraries/{id}/versions`, `PUT /libraries/{id}/versions`, `POST /libraries/{id}/versions`, `GET /libraries/{id}/versions/estimate`,
  `POST /libraries/{id}/versions/estimate`. For a title: `GET /titles/{id}/versions`, `PUT /titles/{id}/versions`, `POST /titles/{id}/versions`,
  `GET /titles/{id}/versions/estimate`, `POST /titles/{id}/versions/estimate`.
- Preview pictures: `GET /previews`, `PUT /libraries/{id}/previews` (`{"on"}`).
- A rule's `condition` with its `value`: `dolby_vision_5` (empty); `hdr` (`any`, `hdr10`, `hlg`, `dolby_vision`); `codec` (`av1`, `vp9`, `h264_10`, `mpeg4`, `mpeg2`, `vc1`);
  `larger_than` (`720`, `1080`) and `smaller_than` (`720`, `1080`, `2160`), in lines; `sound` (`none`, `to_convert`); `container` (`avi`, `ts`, `wmv`); `bigger_than` (1 to 500, in GB);
  `too_short` (10 to 95: the part of its full length, in percent). `convert` does not go with `smaller_than` and `too_short`.
- Rules: `GET /file-rules`, `POST /file-rules`, `PUT /file-rules/{id}`, `DELETE /file-rules/{id}`, `GET /file-rules/found`, `POST /file-rules/{id}/existing` (**asks first**, with the
  numbers of `found`), `GET /file-rules/cases`; for a title `GET /titles/{id}/file-rules`, `PUT /titles/{id}/file-rules`.
- A file a rule met: `POST /media-files/{id}/keep`, `DELETE /media-files/{id}/keep`, `POST /media-files/{id}/search-another`, `POST /media-files/{id}/take-shorter`.

## 11. Connections: `admin_connections`

Each has a list, a test, and add, change and remove. A test takes the same body as adding; with the id of one that is saved (`indexerId`, or `id` for a Usenet server)
its saved secret is used when that field is empty. A change with an empty secret keeps the saved one, as long as the address is on the same host; for another host it has to be typed again. 502 when the other side does not answer.

- **Indexers.** `GET /indexers`: `id`, `name`, `kind`, `url`, `hasApiKey`, `enabled`, `priority`, `failures`, `disabledUntil`, `lastError`, `dailyLimit`, `minSeeders`, `seedRatioPercent`,
  `seedHours`, `callsToday`, `callsWeek`, `failedWeek`, `averageMs`. `POST /indexers/test`, `POST /indexers`, `PUT /indexers/{id}`: `kind` (`newznab`, `torznab`, `nyaa`), `name`, `url`, `apiKey`,
  `enabled`. `PUT /indexers/{id}/options`: the four limits. `DELETE /indexers/{id}`.
- **Torrent sites.** `GET /indexers/definitions`: `{"definitions"}`, hundreds, each with `settings` (`name`, `kind`, `label`, `default`, `options`) to draw a form from, and `unsupported` (why not, or null).
  `POST /indexers/definitions` fetches them anew. `POST /indexers/sites/test`, `POST /indexers/sites`, `PUT /indexers/{id}/site`: `name`, `definitionId`, `url`, `config`.
  `GET /indexers/{id}/site`: what is saved, with `savedSecrets` only by name.
- **Usenet servers.** `GET /usenet-servers`, `POST /usenet-servers/test`, `POST /usenet-servers`, `PUT /usenet-servers/{id}`, `DELETE /usenet-servers/{id}`: `name`, `host`, `port`, `tls`, `username`,
  `password`, `connections`, `priority`, `enabled`.
- **Plex and Jellyfin.** `GET /media-servers`, `POST /media-servers/test`, `POST /media-servers`, `PUT /media-servers/{id}`, `DELETE /media-servers/{id}`: `kind`, `name`, `url`, `token`, `enabled`.
  `GET /media-servers/{id}/options` and `PUT /media-servers/{id}/links`: which library and person there is which here. `POST /media-servers/sync`. `GET /media-servers/webhook`: the path for
  reports of what was watched; it holds a key. Signing in at Plex: `POST /media-servers/plex/sign-in` (`{"signIn": {"id", "authUrl"}}`: open it in a browser), `GET /media-servers/plex/sign-in/{pin}`
  every 2 seconds until `approved`, then `POST /media-servers/plex/sign-in/{pin}` with `{"serverId", "name"}`.
- **Notifications.** `GET /notifications`: `{"notifications", "events": [{"key", "label"}]}`. `POST /notifications`, `PUT /notifications/{id}`: `name`, `kind` (`ntfy`, `discord`, `telegram`, `gotify`, `slack`,
  `webhook`), `url`, `events`, `enabled`. `DELETE /notifications/{id}`, `POST /notifications/{id}/test`. The address is a secret: only its `host` comes back.

## 12. Import: `admin_import`

Still changing: an app builds this last. [takeover.md](../takeover.md) says what it does.

- **The import** of what the old apps and the media servers know. It touches no file.
  - `GET /takeover`: `{"apps": [{"id", "kind", "name"}], "servers": [{"id", "kind", "name", "people"}], "mediaFolder", "run", "runs"}`. `apps`: each Sonarr and Radarr that is connected; `servers`: each Plex and Jellyfin that is
    switched on, `people` the names of those who are linked there, whose marks come along. `run`: the newest, null before the first. `runs`: the last ten, newest first, without `counts`.
  - A run: `id`, `state`, `sources` (`{"apps": [<id>], "servers": [<id>]}`), `createdAt`, `previewedAt`, `finishedAt`, `step` (what it is at, in words), `error`, `counts`. `state`: `previewing`; `previewed` (look at it, and import); `importing`; `stopped` (it can go on); `done`; `failed` (see `error`).
  - `counts`: `[{"part", "plan", "result", "shown", "lines", "bytes"}]`, how many lines there are of each sort. `part`: `library`, `title`, `file`, `mark` (something watched). `plan`: `take`, `here` (it is in AlphaReign already), `skip`. `result`: null until
    it was imported, then `done` or `skipped`. `shown`: the library, or for a mark the person; may be null. Add up the rows for a sum.
  - `POST /takeover/preview` with `{"apps": [<id>], "servers": [<id>]}`, at least one of them: `{"run"}`. It only looks, and changes nothing. 400 while another import or a Go is going on, 404 for an id there is not. Ask `GET /takeover/{id}` (`{"run"}`) every 3 seconds until `state` is another one.
  - `GET /takeover/{id}/lines?part=&plan=&failed=&after=&limit=`: `{"lines": [{"id", "part", "plan", "label", "why", "shown", "result", "note", "size", "addedAt"}], "next"}`. All of them may be left out. `failed=true`: only what was planned and did not come in, with `note` why.
    `why`: why it is not taken. `limit`: 100 when left out, 500 at most. **Paging:** `next` goes into `after`; null at the end.
  - `POST /takeover/{id}/import` (**asks first**) carries out the newest preview, or goes on with one that was stopped; `POST /takeover/{id}/stop` stops it after the line it is at. Both `{"run"}`.
- **The list** of what AlphaReign will do with the files. It starts nothing. `GET /takeover-list`: `{"list", "newest", "waits", "outdated"}`: the one to look at, and the newest
  when that is being made or did not get ready; `waits`: something is left alone until its takeover; `outdated`: more was imported since. A list: `id`, `state` (`making`, `ready`,
  `failed`), `choices`, `into`, `createdAt`, `finishedAt`, `step`, `error`, `summary` (null until it is ready).
  - `summary`: `onlyLooking` (nothing waits: no choices), `titles`, `files` (`files`, `bytes`), `counts` (the same for each kind), `fetchedBytes`, `betterBytes`, `search`, `warnings` (to show
    first, as they are) and `rules`: `key`, `about`, `name`, `theirs`, `ours`, `verdict` (`same`, `differs`, `absent`), `notes`, `titles`, `deletes` (files and bytes that go with ours, or null) and
    `chosen` (`theirs`, `ours`; null: nothing to choose).
  - **The old folders** (from 0.2.0-pre.25 on): `summary.folders`: each folder the import made a library for: `libraryId`, `library`, `folder`, `kind`, `titles`, `files` (`files`, `bytes`), `into` (the id of the library its files go into in this list; null: they stay in one of their own),
    `suggested` (taken when nothing was chosen; may be null), `choices` (`[{"id", "name", "kind"}]`), `how` (`renamed`, `copied`, `refused`; null when they stay), `why` (why it is refused) and `stay` (titles that stay all the same).
    `summary.copies`: what is copied because it goes to another disk or mount, for each disk: `libraries` (names), `files`, `bytes`, `needs` (room at most at one time), `free` (null: not known) and `fits`. Show both before the button: with `refused`, or without `fits`, Go answers 400 with the reason.
  - `POST /takeover-list` with `{"choices": {"<key>": "ours"}}` makes a new one: `{"newest"}`. 400 while one is made. `into` (from 0.2.0-pre.25 on, may be left out): `{"<libraryId>": <libraryId of the target> | null}`, null: they stay. A folder that is not named gets the suggestion, so send all that were changed each time, as with `choices`; 400 for a library of another kind. `POST /takeover-list/{id}/stop` stops that. Ask again every 2 seconds while
    `state` is `making`; the event `takeover` tells when one begins and ends, also one from elsewhere.
  - `GET /takeover-list/{id}/titles?what=&after=&limit=`: `{"titles": [{"titleId", "title", "library", "into", "counts", "place", "now"}], "next"}`; `next` goes into `after`, null at the end.
    `now`: `waits` (the Go can be pressed for it with this list), `undone` (since this list was made: it needs a new one, and a Go with this list leaves it out) or `over` (it is taken over). `what`: one kind, of
    `stays`, `renamed`, `moved`, `converted`, `better`, `fetched`, `deleted`. `GET /takeover-list/{id}/titles/{title}?what=`: `{"files": [{"id", "mediaFileId", "label", "what", "rule", "why", "path",
    "becomes", "bytes"}]}`. One file can be there twice: renamed, and looked for better.
    `into` (from 0.2.0-pre.25 on): the name of the library the title goes into, else null. `becomes` is then a path in that one, and the `rule` of its lines is `into`.
  - `GET /takeover-list/{id}/titles/{title}/beside`: `{"beside": [{"path", "becomes", "bytes"}]}`: subtitles and pictures beside the files. `becomes`: where one goes along to, null when it stays.
- **Go** carries out the list (from 0.2.0-pre.22 on). It is the one question of the takeover; nothing asks after it. So show before the button what it answers:
  - `GET /takeover-go/check?listId=&libraryId=&titleId=`: `{"ahead", "apps"}`, for a library, a title, or without both for everything. The old apps are asked now: see *How long it takes*. `ahead`:
    `titles`, `deleted` and `deletedBytes` (files that go because just-in-time was chosen: **say it beside the button**), `deletedWhen` (from 0.2.0-pre.24 on: sentences that say when they go, which is never at once; null when none goes), `held` (held back before with this list: better make a new one). `apps`: those
    in the way, each `sourceId`, `name`, `kind`, `answers`, `titles`, `some` (names of a few). One that `answers` still looks after them, and must be told to stop there first. One that does not can be said to be switched off.
  - `GET /takeover-go/players`: `{"players": [{"id", "kind", "name", "error", "folders": [{"library", "folder", "theirs", "reads", "fits"}]}]}`: which folder Plex and Jellyfin must have. They may stay for good. Libraries that files go into are among them (from 0.2.0-pre.25 on).
  - `POST /takeover-go` with `{"listId", "libraryId", "titleId", "off": [<sourceId>], "pressId"}`; `listId` is the `id` of `list`, and `off` the apps the person says are switched off.
    `{"outcome": "begun", "id"}`, or `{"outcome": "refused", "apps"}`. 400 with the reason: the list is old, a rule was changed since, or another Go, list or import is going on.
  - `GET /takeover-go`: `{"goes", "waiting": [{"id", "name", "titles"}]}`, the newest first, and the titles that wait by library. A Go: `id`, `listId`, `onlyFor` (null: everything), `state` (`going`, `paused`,
    `stopped`, `done`), `step` (the title it is at), `why` (a sentence, when it waits for something), `waitsForApps` (from 0.2.0-pre.24 on: the old apps it waits for because they do not answer, as in `apps` of the check; empty when it waits for none), `createdAt`, `finishedAt`, `renamed` and `titles`: how many are in each state. Those are `waits`; `moving`, `moved`;
    `free` (its files are in place, what is missing is asked for last), `done`; `held` (held back); `backing`, `undoing`, `undone`; `left` (stopped before it). How far it is: all but `waits`, `moving`, `moved`, `backing` and `undoing`, of all.
  - `GET /takeover-go/{id}/titles?state=&after=&limit=`: `{"titles": [{"id", "titleId", "title", "state", "why", "canUndo"}], "next"}`. Show `held` first, with its `why`.
  - `POST /takeover-go/{id}/pause` and `POST /takeover-go/{id}/stop`: after the title it is at. `{"go"}`. `POST /takeover-go/{id}/resume` with `{"off", "pressId"}`: answers as Go does, as the apps are asked again.
    A Go that waits for an app goes on by itself when the app answers. When the person says that it is off: `resume` with its `sourceId` in `off`.
  - **`pressId`** (from 0.2.0-pre.24 on, may be left out): an id the app makes for each press on Go or on going on, 8 to 100 letters, digits or signs without spaces, such as a UUID. The same id again gives the **answer of the first press** and begins nothing, also after the server was
    started again. So when the answer is lost, send the same once more. A `refused` is an answer too: after the person let an app go or said that it is off, the next press has a new id. After a 400 nothing was kept. The same id for something else is a 400.
  - **How long it takes:** the check, Go and going on ask each Sonarr and Radarr one after the other (so ask for the check once after a Go, an undo or a list has ended, not while one is at work, and show that it loads instead of a number), some requests each. That is seconds when they answer, and up to 60 seconds for each request to one that does not. Show that it works, and wait for five minutes before giving up;
    then ask `GET /takeover-go`, or press again with the same `pressId`.
  - `POST /takeover-go/{id}/undo` with `{"titleId"}`, or `{}` for all of it (**asks first**): the old names and folders come back. `{"titles"}`: how many.
- **Done** (from 0.2.0-pre.22 on): `GET /takeover-done`: `{"state", "since", "left", "stays", "goesLater", "waitsForRoom", "apps", "players", "report", "told"}`. `state`: `none` (nothing came in: show no page), `almost`, `done`.
  - `left`: what is left, each `kind`, `many`, `what` and `todo` (sentences), `some`, `mayStay`. `kind`: `import`, `going`, `held`, `waits`, `files`, `people`, `apps`, and from 0.2.0-pre.25 on `unseen` (files an old app has that are not in the media folder; before, they were among `files`). Show a kind you do not know by its sentences. `stays`: files left alone because it was chosen so. `goesLater` (from 0.2.0-pre.24 on): `{"files", "bytes", "says"}`, files of the takeover that just-in-time still deletes as it was chosen, and when, or null. It is `done` all the same, as nobody has to do anything: show `says` beside it. `waitsForRoom`: a sentence, or null: why files are not converted now.
  - `apps`: `sourceId`, `name`, `kind`, `needed`, `says` (sentences), `off` (how to switch it off, or null). `players`: `name`, `kind`, `says`.
  - `report` (null before the first Go): `begun`, `pressed`, `finished`, `titles`, `states`, `files`: `[{"what", "planned", "done", "bytes"}]`. `told`: the reports as they were when it was said, `[{"id", "at", "report"}]`.
  - `POST /takeover-done/may-stay`, where a `mayStay` is true: what could not come in may stay as it is. With `{"kinds": ["files"]}` (from 0.2.0-pre.25 on) only these kinds of `left`; without it, all of them. Better offer it for each, below its `todo`. Answers as the `GET`.
  - It is said once: a message of the person (`notices`), and the event `takeover_done` of the notifications.
- The apps it comes from: `GET /import/sources`, `POST /import/sources/test`, `POST /import/sources`, `PUT /import/sources/{id}`, `DELETE /import/sources/{id}`; `POST /import/sources/{id}/run`, `GET /import/runs`.
  The test takes `id` too, for one that is saved: with an empty `apiKey` its saved key is used, only at the saved address (scheme, host and port); for another it has to be typed again (400).
