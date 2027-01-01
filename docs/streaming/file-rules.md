# Conversion profiles, kept versions and file rules

Plan for the releases after 0.2.0-pre.10. **Built: steps 0, 1 and 4** of the order below, and own rules (what differs from the plan
is under "Built" and "Built: the rules"); deleting originals and the rest are not. The owner converts for two reasons: files that play
**natively** on every device, above all those downloaded to an iPhone, iPad or Mac; and **smaller libraries**.

- A **profile** says what a converted file looks like. Several can be made; a library uses one or more; a title can choose
  its own; new files by themselves, existing ones after count, hours and space were shown (`v51jqtt8`, `qe2m83ax`).
- A **version** is what a profile made from a film, kept beside the original.
- A **rule** says what happens to a download that is the wrong kind of file.

## The profiles

Every result is an MP4 that Apple's own player takes: `hvc1` or H.264, AAC, E-AC-3. Work is done whenever nobody watches,
one file at a time, new files first; it stands still when somebody starts.

| | **For iPhone, iPad and Mac** | **Smaller library** |
|---|---|---|
| For | Downloads, any player. First: Anime, Anime Ours | Size. For example Kids Movies |
| Picture | **Copied without loss** if HEVC (8 or 10 bit) or 8-bit H.264, up to 1080p and 10 Mb/s. Else HEVC 10 bit, quality 21 | HEVC 10 bit, 1920x1080 at most, also from 4K. Quality 18 |
| HDR | As it is | HDR10 stays HDR10; HLG stays; Dolby Vision 7 and 8 become their HDR10 or HLG |
| Sound | Every track: AAC and E-AC-3 copied; others become AAC stereo, and E-AC-3 5.1 if surround | The same; lossless tracks go. An E-AC-3 Atmos track is kept and goes first (`eez0ygbj`) |
| Made when | The file is **not native**, or too large | A **sample** says it gets at least a quarter smaller |
| On the Apple TV and a 4K HDR television | Plays natively, as sharp as the original up to 1080p | Plays natively, right HDR colours; softer than 4K, no Dolby Vision |

Also built in: *Most support* (H.264 up to 1080p; 4K stays HEVC 4K): native on the Apple TV, but SDR below 4K. What plays
untouched on the Apple TV today is left alone; while an original exists, it gets the original.

**Why HDR10 is kept:** the graphics chip's change to SDR is too dark (`8n5axtk9`), and SDR looks poorer on the television.
On a screen without HDR, Apple's player adapts a file by itself, if the server sends it whole. A browser gets a live conversion.

**This replaces earlier decisions:** "4K stays 4K" does not hold for *Smaller library*. "Keep the lossless track too" does not
either: MP4 cannot hold it, and it is much of the size. Atmos that exists only in TrueHD is lost: no free encoder writes it.

## Subtitles in an MP4

MP4 holds plain text only. Nothing is thrown away; it lies beside the film:

| In the original | In the MP4, for every player | Beside it, for our player |
|---|---|---|
| Plain text | The same, all languages | |
| Styled (ASS) | Plain lines with italics. Signs in [brackets] when nobody speaks; karaoke and drawings left out | The styled file and its fonts: it looks as before |
| Pictures (PGS, DVD) | Text only if the subtitle search finds one in that language | The picture subtitles |

**What Apple's player loses:** styles, places on the screen, karaoke, some signs, and picture subtitles without a text. Several
sound tracks and chapters work. *Burn in one language* is a choice, off; the picture must then be encoded.
Today's code leaves styled subtitles out of an MP4 altogether, so the plain lines are new.

## Quality, and the sample

Measured on the NAS on 2026-12-27, with `hevc_vaapi` in 10 bit; clips of 14 to 22 seconds, one scene each:

| Clip | Original | Quality 18 | 21 | 24 | Speed |
|---|---|---|---|---|---|
| Three 4K HDR films | 12.5 to 26.3 Mb/s | 3.0 to 4.9 (VMAF 94 to 96) | 2.0 to 2.7 (93 to 95) | 1.3 to 1.6 (90 to 93) | 2.2 to 3.1x |
| 1080p, 8-bit H.264, grain | 5.9 | **11.6** | **7.7** | 5.0 | 3.7 to 3.9x |
| 1080p, 10-bit H.264, anime | 13.9 | 3.9 (98.2) | 2.4 (97.6) | 1.5 (96.6) | 1.9x |

- **18 for *Smaller library*:** beside the original it looks the same; 24 loses fine detail in the dark. **21 for devices:** a third
  smaller on the anime clip and hardly worse.
- **Constant quality** (`-qp`, which the engine has) with `-compression_level 7`: twice as fast at the same size. With a rate and
  a cap (QVBR, 6 and 10 Mb/s) the chip ignored the quality: 21, 24 and 27 gave the same file.
- **A sample first:** eight pieces of 10 seconds, about a minute of work. Above 10 Mb/s, 21 is tried. A film that would not get
  a quarter smaller is **left alone, and the reason shown**: so a grainy film never grows.
- **Nor does a version for devices.** When the pieces say that it would be larger than its original (5 % are allowed), the next lower
  quality is taken, in steps of 3 down to 30. If that does not do, a picture the devices can play is copied instead. Is there none, the
  version is made in the lowest quality tried, and a note says that it is larger. Copied pictures are not measured.

## Hours and space

A day has 16 hours in which nobody watches.

| | Files | Work | Space |
|---|---|---|---|
| **Kids Movies in 4K** | 139 (233 h) | **about 85 hours, 5 to 6 days** (75 to 105 hours) | **1.96 TB become about 0.5** (0.4 to 0.65) |
| Kids Movies in 1080p | 54 (78 h) | samples, 1 hour; 20 hours if all were made | 0.25 TB; most will stay as they are |
| Anime, both libraries, copied | 764 | about a minute each (estimated): 13 hours | about 0.55 TB beside the originals |
| Anime, 10-bit H.264 | 37 (15 h) | 8 hours | under 0.05 TB |
| Anime, AV1 | 48 (19 h) | **not measured**; perhaps 10 to 20 hours | under 0.05 TB; may be larger than the originals |

- **Kids Movies in all: 2.2 TB become about 0.75**; 2.7 until the originals go. Sound is counted with 1 Mb/s (E-AC-3 and AAC stereo);
  every further language in 5.1 adds about 0.1 TB. Two films in Dolby Vision 5 and three in AV1 take longer. Decoding
  each version once, as a check, comes on top and is not measured.
- **Anime in all: 30 to 40 hours, 2 to 3 days, 0.6 TB.** 680 of 849 files have styled subtitles, 147 picture subtitles: the
  table above is the rule here, not the exception.
- A copied picture is no better than one made in that same minute at the download; but it is there at once, and it can
  take the original's place.
- **New Kids Movies are better downloaded in 1080p** than converted: no hours, no second loss. The quality profile can say so.

## Which version a device gets

1. What the person chose. 2. Without what is too large for the connection. 3. What plays without encoding; of that, the best
picture for the screen; the original wins a tie. 4. Else a live conversion of the cheapest one.

Changing while playing means a short pause; a stream that stalls takes the smaller version first.

**Downloads:** the version kept for that kind of device, also when it is smaller than the original; for a film, a season and a rule alike. Only
who chooses *Original* gets the original. A download asked for before the version was made stays the original.

Apps show "Version: iPhone, iPad and Mac, 1080p, 700 MB" and offer *Automatic, Original, …*, also for
downloads. Older apps get the right version by themselves. The app must learn to say that it is on mobile data.

## Deleting the original

"Delete the original when the version is proven": for each library and profile, **off at first**. Before an original goes:

1. The version was **decoded to the end** without an error; same length (within a second) and number of pictures.
2. Every sound language, subtitle and chapter is in it or beside it, and the kind of HDR is right.
3. Pictures at 20 places were compared with the original: finds black, green, dark or shifted ones.
4. For the profile as a whole: five of its versions were watched for ten minutes or more, one on the Apple TV, and none
   failed. Until then the switch cannot be turned on. A version that ever failed to play never counts as proven.

The original then moves to `.alphareign-replaced` for **30 days**, as replaced files do today, and can be put back with one press.
Only after that is the space free; for a torrent that seeds, after the seeding.

Switching it on deletes nothing: it shows the originals that have a proven version, with count and space, and waits for a
press. The 30 days begin then. Files AlphaReign did not download are listed apart and must be ticked.

The film **remembers the quality of its original**; otherwise the search for better versions would fetch the 4K file again.

## Rules, and Dolby Vision 5

A rule reads the facts of a file before it is placed: *only mark*, *make a version*, or *find another version*.
**Every rule is off at first.** Two are ready to switch on: Dolby Vision 5, and much too short.

**Dolby Vision 5:** this release is blocked for this film, and another is searched for. The old file goes only when the new
one is here, has **at least the same resolution and place in the quality profile**, fits no such rule, and passed check 1.
Until then the old one stays. After 7 days it gets an SDR version in 1080p, so that it can be watched everywhere; the
search goes on with new releases, at most three downloads. The nine files there now can get their versions at once: 10 hours.

- Needed: a search that takes the same quality, not only a better one; a block for one film that also knows the release at
  other indexers; a check before the import overwrites a file of the same name; a record of where files came from.
- A season pack may serve a single episode (the owner, 2026-12-28); packs are judged by episode; torrents go on seeding; *Keep it anyway* and a release chosen by hand win over a rule.
  Files already there are only listed. A child's profile sees no change.

## What must be built

- One engine for all: that of the downloads for devices. The old converter (`convert.rs`) spoils HDR and subtitles; it goes.
- In the engine: samples, `-compression_level 7`, 10-bit H.264 sent to the graphics chip (fails today), a limit on **width**
  (a wide 4K film would become 2592x1080), plain lines from styled subtitles.
- Tables for profiles, libraries' profiles, versions, rules and their cases. Versions lie in `.alphareign-versions` in the library, hidden
  from Plex and Jellyfin; when the original goes, its version moves to its place under the usual name.
- Calls: `/conversion-profiles`, `/libraries/{id}/versions`, `/titles/{id}/versions`, `/file-rules` for admins; `versions` and `versionId` for apps.

## Order: each step can be released alone

| Step | What the owner has afterwards |
|---|---|
| 0. HEVC measured, files counted: **done**. Left: AV1 speed | Real hours |
| 1. Profiles, versions, both built-in ones above, samples, subtitles, the server's choice, checks 1 to 3 | Anime downloads that play natively anywhere; Kids Movies in 4K converted in about a week, beside the originals |
| 2. **Deleting the original**, 30 days, putting back | Kids Movies at a third of its size, when he trusts it |
| 3. Apps: version shown and chosen, mobile data | Control on the device |
| 4. Rules: mark, version after 7 days, the Dolby Vision 5 search and replacement | Wrong downloads replace themselves |
| 5. *Most support*, burning in | The rest |

## Built

- `crates/ar-stream`: `conversion.rs` (profiles, and what is done with a file), `versions.rs` (queue, sample, making,
  checks, choice). Routes in `ar-server/src/version_routes.rs`, contract in api.md.
- A version is `.alphareign-versions/<file>-<profile>/film.mp4` in its library, with its styled and picture subtitles
  (`s<track>.ass`, `.sup`) and fonts beside it. The library scan passes over that folder.
- Plex and Jellyfin pass over a folder whose name begins with a dot; Emby does not always. So `.alphareign-versions` and
  `.alphareign-replaced` also hold `.ignore` (empty), `.embyignore` and `.plexignore`. Folders that are there already get them
  when the server starts. Never put such a file into the library's own folder: it would hide its films.
- In the engine a version has the negative number of its row where a media file is asked for.
- Nothing here writes to or deletes an original. When an original is gone, its versions go within a minute, or after a day when it was
  replaced and is kept to be put back. When it was replaced, its version is made again.
- Before a version is ready (`look.rs`), its picture is compared with the original's at up to 20 places, on the size of the
  version (at most 1920 wide), HDR with HDR, both decoded by the processor. A picture that is green, black, purple, shifted, of another
  moment, too dark or bright, wrong in parts or clearly worse is not used, and the reason is shown. Copied pictures are compared too.
  One place in the sample is looked at first, so a chip that makes a wrong picture leads to the next way of converting.
  Lost grain is not an error. Blur alone, in a film without fine detail, is not always found.
- The numbers before converting (`estimate.rs`) come from three short pieces of up to five of the files, as a range, and are
  corrected by what was made. No hours or space are shown before the first file was tried.
- A version that does not play is left out for that device; after two of one kind, for that kind; after different kinds, for all.
  "Use it again" forgets it.
- After the update no library has a profile, so nothing is converted until one is chosen. Then new files are converted by themselves, and
  existing ones after "Convert existing files".
- Changing a profile leaves its versions as they are. "Make them again" shows count, hours and space first.
- Not as planned: AC-3 is converted; only AAC and E-AC-3 are copied.

## Built: the rules

`crates/ar-rules`: `condition.rs` (what a file or a release name must be), `lib.rs` (rules, cases, what follows). Routes in
`ar-server/src/rule_routes.rs`. In the web pages: Settings, Quality, "Unwanted files", and the settings of a title.

- **A rule** has one condition with plain choices: Dolby Vision 5, HDR, how the picture or the sound is stored, larger or smaller than
  a picture size, the kind of file, more than so many GB an hour, shorter than a part of its length. It holds for all libraries or some.
- **Which files:** those that an automatic download brought after the rule was switched on. A release chosen by hand, a file with
  *Keep it anyway* and a title taken out of the rules are left alone. **Files that are there already are counted and listed**, also for a
  rule that is off; nothing is done with them before "Start with these files" is pressed.
- **Look for another release:** the first file of a film is always placed, so there is something to watch. Its release goes on the
  blocklist for this film only, known by its name at every indexer. The search takes the same quality or a better one: every 6 hours at first, then
  daily, after 30 days weekly. Two are downloaded at a time, and at most three for a file; "Try three more" goes on.
- **The new file takes the place only when** its picture is at least as large, its place in the quality profile at least as high, it is not
  more than 5 % shorter than the old one (or a person took it, see below), fits no rule that converts or replaces, and was **read to its end without an error** (`engine.md`, Reading a film to its end; it goes on after a stop of the server). Else its release is
  blocked too and the old file is not touched. A 1080p file may so be replaced by another in 1080p, a 4K file only by 4K.
- **A little shorter:** a disc often lacks the recap, the preview or the credits of the stream: of 25 minutes, 5 % are 75 seconds. When
  everything else is right and it is 5 to 12 % shorter, nothing is replaced by itself. Its files stay for 7 days, and "Unwanted files" shows both lengths
  with the button *Take the shorter one*; for a season pack it takes every episode it is offered for. The search goes on meanwhile, and it counts as one
  of the three. A file has one such offer; later ones that are too short are not kept. When it is taken it is read to its end like any other, and the
  old file is kept for 30 days. More than 12 % shorter is refused.
- **What was refused goes:** the files of a Usenet download at once, those of an offer when it is over (after 7 days, or when the file was replaced or is kept). A
  torrent first seeds as set under Torrents, by default to a ratio of 1 or for 72 hours; one that was stopped early goes at once.
- **Languages:** the new file must have sound in the language the old one begins with, and in every other one the old file has that is
  the title's own or named in "Languages of releases". A track without a language is not held against it. When the new file begins in
  another language, such as German before English and Japanese, AlphaReign still starts with the language that was heard first
  before, in the browser, the apps and downloads. The file itself is not changed, so Plex and Jellyfin go by its own mark. A
  release chosen by hand begins as it says itself. A release, or a pack, whose name gives its languages and lacks one of these is not downloaded; a name
  that says nothing, or only DUAL or MULTi, is no reason against it. Subtitles are not compared.
- The old file then goes to `.alphareign-replaced` for 30 days. If a move fails, it is put back.
- **A season pack may serve an episode** when no release of the episode alone fits. Packs of its season alone are taken, once the season has wholly aired; how
  many episodes are wanted does not matter here (for ordinary searches that threshold stays). It is downloaded once for all episodes of the season whose
  cases wait and have no release of their own, and is one try for each. Only those episodes are taken from it. Every other one stays as it is, also when the
  pack has it in a better quality, and a missing one stays missing. Each file is proven by itself; one that is not right is refused for
  its episode only. A file that holds two episodes is used only when both are waiting. What is not used goes with the download's folder; a torrent seeds first and is then
  cleaned up as usual. A pack whose list of files names none of the episodes is stopped before it is fetched, if it is a torrent.
- **A pack is judged by its first episode** (torrents): the first wanted episode is fetched alone and checked for its rules, languages, picture and length
  before the rest. When a rule, a language or the picture is wrong, the rest is not fetched and the search goes on. A length or a file that
  cannot be read can be the fault of that one episode, so a second one is fetched before the pack is given up. Two that are a little shorter: the pack waits
  as an offer with what is there, and the rest is fetched when it is taken. Usenet packs are fetched whole: they mostly come as one set of archives with
  hidden names, in which no episode can be found or opened before all of it was fetched and unpacked.
- The download is tied to the cases (`file_case.download_id`, `download.for_rule = 2`), not to the episodes as an ordinary pack is, so that the
  episodes that are searched for in the ordinary way do not wait for it. After an ordinary pack did not hold an episode, no pack is taken for it.
- A release whose name already says it (Dolby Vision without HDR10 from the web, AV1) is not downloaded. An ordinary better version that fits a
  "look for another" rule is refused in the same way; after three of them no better quality is searched for that film.
- **After 7 days** without another one, or at once with *convert*, a version is made, also in a library without a profile. From Dolby Vision 5 it is
  always SDR in 1080p. The search goes on. Converting is not offered where it would not help (too short, too small).
- **Taking it back:** a person can take a release off the blocklist, or keep the file. Changing a rule or switching it off lets go of what it has
  not finished and takes its releases off the blocklist. Files that were replaced stay replaced.
- Not as planned: the version of a file that is there already is made after 7 days, not at once,
  unless the rule says *convert*. There is no rule for "broken": a file that ends early is found only when it is a replacement.
- Torrents whose file was refused go on seeding. A child's profile cannot see or change any of this.

## Tests and risks

- Every result is opened by Apple's player in a test on a Mac and an Apple TV simulator; HDR on the television by eye, once.
- Real anime shapes, made up: two sound tracks, styled subtitles with signs and fonts, PGS, 10-bit H.264, no parameter sets.
- Each check before deleting must catch its fault: cut, black, missing track. A full disk and a restart at every point.
- **Encoding is a loss for good.** Hence the samples, the checks and the 30 days.
- **Few clips were measured.** The samples show each film's size before the work; the first five films are looked at on the
  television before the rest is started.
