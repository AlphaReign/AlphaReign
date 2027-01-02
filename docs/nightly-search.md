# The nightly search, and every way it can replace a file

Once a night AlphaReign looks for everything that was asked for and is not there, and for a better file where one on disk
does not meet a wish of its library or title. This page was written before it was built; the tests named here hold it.

## What is looked for

| Why | What | Since |
|---|---|---|
| `missing` | Every requested film, episode and album without a file that has aired or come out | The retries after 15 minutes, 1, 6 and 24 hours stay as they are; the night neither starts nor moves one |
| `reported` | Files somebody reported, which are to be replaced. See *A file that was reported* | 0.2.0-pre.23 |
| `dub` | Files without the dub, where dual audio is preferred or required; also just-in-time, while the file is not watched | New |
| `codec` | Files that have the dub in AV1, where a release in H.265 or H.264 with the dub may be taken. See *H.265 and H.264 before AV1* | 0.2.0-pre.23 |
| `words` | Files whose release has nothing of the preferred list, or lacks a required word | New, and **off** unless the setting `nightly.words` is switched on; only where the quality profile allows upgrades |
| `quality` | Files below the cut-off of their quality profile | Was 10 files every 6 hours |
| `group` | Episodes of another release group than their season | Was 5 every 6 hours |

- **The time** is a setting (`nightly.hour`, 2 o'clock; the quiet hours are 1 to 5). A server that was off then catches up within
  six hours. Six hours after the start the run ends; what was not reached is first in line the next night.
- **Limits:** one search at a time, each indexer with its usual pause, and only so many calls to each indexer, see below. The number of
  better files in one night follows from the disk and the hours, and is at most `nightly.most_files`, see *How many better files a night brings*.
- **Newest releases** are read every 15 minutes as before, and now also bring a dub for a file on disk. That costs no search.
- **Films that are not out** have their details refreshed once a day (was every two days).

## How much an indexer is asked

Indexers block accounts that ask too much, and then what is missing suffers too. So:

- **A night has a limit for each indexer.** Where a daily limit is set, it is half of that. Everywhere else it is `nightly.most_calls`, **300**.
  A normal day costs an indexer 250 to 500 calls, and paid accounts allow about 2,000 or more a day, so both fit. Free accounts
  allow far less: those need a daily limit of their own.
- **Every call counts**, also the second way of asking in one search, the further pages of an answer, and what the day's own searches
  send during the night. When none is left, a search ends with what it has; none is sent beyond the limit, nor beyond a daily one.
- **Who says "enough" is left alone.** After HTTP 429, or the newznab errors 500 (requests) and 501 (downloads), from a search, the
  newest releases or the fetching of an NZB file, that indexer is not asked again in that night. The others go on.
- **The night ends** when each indexer has reached its limit. What was not reached stays first in line, and the report says how many.

**The order of a night**

1. Files that were reported, every night. Then missing items and files without the dub, every night, two and one in turn. The episodes of one season that lack the dub stand together.
2. Only then `codec`, `words`, `quality` and `group`, with what is left. Where nothing better was found, a file is looked for again after **7** nights, then after
   **14**, then every **30**. It starts anew when the file is another one, when something was found, or with *Look again*.
   A night that is begun by hand keeps to this too, and so does a file whose quality profile or preferred list was changed meanwhile.

In each of the two, what was looked for the longest time ago goes first.

**One search for a season without the dub.** Where two or more episodes of a season lack it, the season is asked for once in a night, and what comes
is judged for each of them. An episode gets no search of its own at an indexer that gave **its whole answer**:

| Indexer | Asked for | The answer is whole when |
|---|---|---|
| newznab | The season by its TVDB number, and its pack by name; for anime also each name of the title alone | Every page was read. More pages than two calls for each of the episodes are not read |
| torznab | The same | It has fewer than 50 releases: how many more there are is not told |
| nyaa | Each name of the title alone | It has fewer than 75, one page |
| A site with a definition | Each name of the title alone | It has fewer than 20 |

Where it is not whole, such as for a show with many hundred releases, and where a season by number brought nothing for an episode, that episode is searched for by
itself as before. So no release is missed for the sake of fewer calls.

Tests: `without_a_daily_limit_a_night_has_one_of_its_own`, `missing_and_dub_go_first_and_the_rest_gets_what_is_left`,
`a_file_with_nothing_better_waits_7_then_14_then_30_nights`, `one_search_serves_every_episode_without_the_dub`,
`an_answer_that_is_not_whole_leaves_each_episode_its_search`, `an_indexer_that_says_enough_is_left_alone_for_the_night`,
`the_report_says_how_many_were_not_reached`.

## How many better files a night brings

What is missing does not count here. For the others the smallest of these holds, looked at again before each file:

| | So many | Why |
|---|---|---|
| The setting `nightly.most_files` | **60** files, or up to three whole seasons when only season packs came | A new wish does not fetch a whole library at once |
| The free room | As many as fit in **a tenth** of what is free on the disk beside *Minimum free space* and everything still to come | The old files are kept for 30 days beside the new ones |
| The hours | As many as the line brings in what is left of the six hours, at the pace of the last 20 downloads that came. At least one | Nothing piles up for the day |
| The calls | No number of its own: when each indexer has reached its limit, the night ends | See above |

- A file counts as large as those of tonight's plan are on average, or as those that came tonight when they are larger.
- A season pack counts with all its files. The first of a night may be of any length, or a long season would never get one. One that would go over the
  limit waits, and goes first the next night.
- What has no place keeps its place in the line.
- **What a Go of the takeover has handed over goes last**, behind all that was there before, whatever it lacks: a whole library that comes over at once
  would else take every place of many nights. It gets the places that nobody else needs, until its takeover is done ([takeover.md](takeover.md)).
- **Everything still to come** is what the downloads still fetch, and what a conversion or a copy of the takeover still writes beside an original that stays.
- **A download that fails gives its places back**, and so does one episode of a pack whose file was refused. The night then looks first for the same
  episodes again: it takes the next best release it knows, which costs no call, and searches only for what had no search of its own in this night.
  Then comes what was left out because there was no place. A night that had looked for everything goes on for this, until its six hours are over.
  What a person stopped gives its place back too, and is not looked for again in this night.
- What is missing goes on by itself after a failure, at night as by day.

Tests: `a_download_that_fails_gives_its_places_back_and_the_next_best_comes_first`, `a_night_brings_no_more_than_a_tenth_of_the_free_room`,
`a_slow_line_brings_what_it_can_in_the_hours_that_are_left`, `the_report_says_what_failed_for_something_missing_and_what_came_instead`,
`a_night_whose_hours_are_over_does_not_go_on_and_a_stopped_download_is_not_replaced`, and in `night/places.rs` of ar-rules
`a_night_takes_three_whole_seasons_or_as_many_files_as_the_setting_says`. With the takeover: `what_a_go_has_handed_over_takes_no_place_of_the_night_from_others`,
`a_title_counts_as_handed_over_until_its_takeover_is_done`, `the_night_leaves_the_room_to_a_file_that_is_being_converted`.

## A season pack for the dub

Where several episodes of a season lack the dub, one pack that has it is better than many single episodes. As with missing episodes, quality
decides first, and at the same quality the pack goes before the single episodes.

**When a pack is taken**

- The season has wholly aired, and its episodes that lack the dub **count like missing ones**: together at least three, or half of the season.
  Below that, single episodes as before. An episode counts only while something better may be looked for: not when its file is good enough, was
  watched by everybody, or had its three tries.
- The name of the pack says that it has **both sounds**, and it is of this one season.
- **It fits on the disk** with every old file still kept: its size (twice for Usenet, which unpacks it), what other downloads still have to
  fetch, and *Minimum free space*. Kept files are never deleted early to let such a pack in. Without room, single episodes are taken.
- A search for a missing episode takes such a pack too, so that the missing ones and the dub come together.

**What the import does**: each file of the pack is judged by itself, with every check of the table below.

| Episode | What happens |
|---|---|
| Lacks the dub | It gets the new file when that passes, and its old one is kept for 30 days |
| Missing | It is imported, also when nobody asked for it, as with every pack |
| Has a file that is right | It stays. Only a better quality that also has both sounds replaces it |
| Its new file is broken, shorter, without the dub ... | It stays, and the pack is blocked for this episode by name. The other episodes are not held up by it |

A pack **without a dub** replaces nothing. It is blocked by name for every episode it was taken for, and the missing ones it holds are kept.
While one of the episodes is watched, the whole pack waits.

**Limits for a season**

- At most **three** such packs in 30 days, and one search for packs a day, which is shared with the search for missing episodes.
- The same pack is never taken twice for a season, by its name, whichever indexer has it and however it ended.
- It counts as a try for each of its episodes: three in 30 days, and after three that were not right the search for that episode ends.
- It counts with all its files among the better files of a night, see above.

Tests: `a_pack_for_the_dub_is_taken_before_single_episodes_from_three_on`, `below_the_threshold_the_dub_comes_by_single_episodes`,
`missing_episodes_and_those_without_a_dub_are_counted_together`, `of_a_pack_only_the_episodes_that_gain_get_a_file`,
`a_pack_without_a_dub_replaces_nothing_and_is_blocked_by_name`, `a_season_gets_three_packs_in_30_days_and_none_twice`,
`a_pack_that_does_not_fit_beside_the_kept_files_is_not_taken`, `no_kept_file_goes_early_for_a_pack`, `a_pack_counts_with_all_its_files_for_the_night`,
`an_episode_somebody_watches_holds_the_whole_pack`, `a_pack_that_fails_lets_the_missing_episodes_go_on`.

## H.265 and H.264 before AV1

Most Apple TVs cannot play AV1, so the server has to convert such a file each time somebody watches it. And a file that is much smaller than the
one it replaces is most likely a worse picture, whatever quality its name says. Both are told by the name and the size of a release, before anything is fetched. They hold
wherever releases are put in an order: at night, for season packs, for what is missing, for the file rules, and in the list a person sees after a search by hand.

**The order of releases that may be taken**

1. What the title and its library prefer, such as the dub.
2. **Its place**, whatever its quality is otherwise:
   1. every release of 720 lines or more that does not say that it is AV1,
   2. AV1 of 720 lines or more,
   3. what has fewer than 720 lines, or does not say how many, such as a DVD,
   4. AV1 with fewer lines.

   So AV1 is taken when nothing else of at least 720 lines fits as well, and a DVD does not go before AV1 in 1080p. This holds also where a dub brings a
   lower quality than the file there. A low quality that a person put before one of 720 lines or more in the quality profile counts as the first place: that
   order is theirs. A preferred release group or word other than the dub does not bring AV1 forward.
   Who wants AV1 writes `AV1` into the preferred or required list: then it is as good as any.
3. The quality.
4. **One that is much smaller than the file there after the others of its quality**: after single episodes, season packs and every indexer. Before those, and after
   all others of the quality: **a torrent that has one seeder by what its indexer says**. So Usenet goes first, then torrents with two seeders or more, or whose
   indexer says nothing of them, whatever indexer the library prefers. One with no seeder is not taken at all, as before.
5. The rest as before: a whole season, the indexer, proper, seeders, custom formats.

**Much smaller** is less than **half** of what the same picture would take in the codec of the release. H.265 counts as 60 % of H.264, AV1 as 50 %, older codecs such as
MPEG-2 as 200 %, and a name without a codec as H.265. Beside a file of 1.6 GB in H.264 that is:

| Release, 1080p | Much smaller below | Of the file there |
|---|---|---|
| H.264 | 800 MB | 50 % |
| H.265 | 480 MB | 30 % |
| AV1 | 400 MB | 25 % |

A release with fewer lines may be smaller by as much as its picture is: 720p for 1080p by four ninths. Of a season pack and of a file with several episodes each episode
counts with its share. Nothing is refused for its size: where there is nothing else, the small one is taken.

**A dub that is here in AV1** may be replaced: the night looks for a release that says it has both sounds and H.265 or H.264, whose quality is not lower, and which
matches no less of what is preferred. It is not looked for every night, but like `quality` after 7, 14 and 30 nights, and only as a single release, not as a
season pack. The import reads the new file: when it is in AV1 after all, or has no dub, the old one stays. The old file is kept for 30 days as always.
**For a better quality, a word or the group of its season alone, AV1 does not take the place of a file in another codec**: 1080p in H.264 stays when there is
only 2160p in AV1, which the server would have to convert each time. So no file goes back and forth either. It may when AV1 is asked for by name, when the file there
is AV1 already, and, for a better quality, when the file there has fewer than 720 lines and the new one 720 or more. The import looks at the
picture itself, so a release that does not say that it is AV1 is found out. It holds too for a season pack that came for a missing episode: the episodes that are there keep
their files. Who takes a release by hand gets it.

**A season pack in AV1** waits while one of the episodes it is for has a release of its own of 720 lines or more in another codec.

**The page says why** in one sentence: at a release in the list of a title, why it stands behind others; in the report of the night and in the history, why this
one was taken and how many in AV1 were left.

Tests: `av1_comes_last_and_a_much_smaller_file_after_the_others_of_its_quality`, `av1_is_taken_when_nothing_else_has_the_dub`,
`a_dub_in_av1_gives_way_to_one_in_h265_and_is_kept`, `a_release_group_or_a_word_never_puts_av1_in_the_place_of_another_codec`,
`a_pack_in_av1_waits_for_the_episodes_that_have_another_release`, `a_release_below_720_lines_does_not_go_before_av1`,
`a_low_release_of_one_episode_does_not_hold_a_pack_in_av1`, `a_better_quality_alone_is_no_reason_for_av1`,
`a_pack_in_av1_for_a_missing_episode_leaves_the_others_alone`, and in `codec.rs` of ar-indexers
`how_much_smaller_is_much_depends_on_the_codec_and_the_picture`, `av1_stands_behind_720_lines_and_before_fewer`,
`for_a_better_quality_av1_only_takes_the_place_of_av1_or_of_a_low_picture`.

## A file that was reported

Somebody says that a file is not right, and an admin chooses *Replace the file* (or the setting *Replace a file when a problem is reported* does it at
once). **Nothing is deleted for it.** The report may be wrong, and there may be no other release.

1. The release of the file is not taken again, by its name, at every indexer.
2. Another one is looked for at once: in no lower quality than the file, with the dub if the file has the one that is wanted, in the usual order.
3. It is judged at the import like every file the night brings, see *Every case in which a file goes*. Then it takes the place, and the old file is kept for 30 days.
4. One that is not right is refused, and the next best is taken. After three a person decides, see *What stops the same item*.
5. When nothing is found, the file stays. The page says so, and those who reported it and the admin are told once. Every night looks again, first of all. With
   the nightly search switched off it is once a day.

Three checks are different, as the file there is the one that may be wrong:

- It may have been watched, be of a release chosen by hand, or be of a case of a file rule.
- The **length** is compared with the running time of the title when that is shorter than the file.
- The sound the file **begins with** has to be in the new one only when it is the title's own or one of the setting *Languages of releases*.

It ends when the file is another one, when it is called *good enough*, when its release is taken off the blocklist, or when the file goes because it was watched.
Albums are replaced by a release a person chooses. *Delete and search again* at a file still deletes it at once: that is what it says.

Tests: `a_reported_file_stays_until_another_release_took_its_place_and_is_kept`, `without_another_release_the_reported_file_stays_and_the_night_looks_again`,
`one_that_is_not_right_is_not_put_in_the_place_of_a_reported_file`, `a_wrong_language_or_length_of_a_reported_file_does_not_hold_the_right_one`,
`a_reported_file_that_is_good_enough_after_all_stays`, `a_reported_file_that_is_gone_or_watched_is_no_reason_to_fail`.

## A release that is only "dubbed"

It may have lost the original sound. So it is taken only for an episode or a film that is **missing**, and only where the library does not
*require* both sounds. For a file on disk it is not even fetched. When a pack or its name hides it, the import refuses it: no download
AlphaReign chose itself takes the place of a file whose original sound it does not have. Test: `a_dubbed_release_is_only_for_what_is_missing`.

## It works by itself

Nobody has to say yes to anything, also not in the first night after an update. What keeps the files safe is below: every check at the
import, the old file that is kept for 30 days, and the limits. What a person can do is a choice, and nothing waits for it:

- **Good enough**: nothing better is looked for, for this file.
- **Put back**: the old file comes back, see below.

Test: `the_first_night_replaces_by_itself_also_files_it_did_not_fetch`.

## Whether a file has the dub

Its own sound tracks say it, as they were read from the file: one in a language of the setting *Languages of releases* that is
not the title's own. A commentary does not count. When a track does not say its language, or the file was not read yet, the
release name decides, and only "has it" counts as known: a file nobody can tell about is **not** replaced.

"Wanted" is the library's *dual audio* setting, or an entry of the preferred or required list of the library or title that says the same
(`Dual Audio`, `Multi Audio`, `Dubbed` ...). A title whose own language is among those taken has no dub to wait for.

### What failed is not taken again at once

A torrent that **no peer answered** for, or from which nothing arrived for `torrents.stall_minutes`, held its place for half an hour. The same torrent then rests
for **7 days**, from whichever indexer it comes, and the next best release may be taken at once. It is known by its info hash; where the hash of
one of the two is not known, such as behind a link to a torrent file, by its name within the title. Two torrents of one name and different hashes are two.

- Why 7 days: a swarm that is gone rarely comes back within days, so a shorter rest costs half an hour a night for nothing. A longer one would miss a torrent whose only
  seeder was away. It is also the first wait of the night after nothing better was found.
- One that was **published less than two days ago** rests for 12 hours, as its first peers may still come. That is longer than a night.
- After the third failure it is blocked for good, as before. Who takes it by hand, or takes it off the blocklist, can have it at once.

**A family of posts that is not whole.** Episodes of one group and season are often posted together and go together. When the posts of a group were incomplete
for **two episodes of a season** within a day, its other Usenet releases of that season come after the others **of the same quality**, for that day.

- None is refused and none gives way to a lower quality: where the group has the only release of a quality, it is taken as before.
- Downloads that were begun side by side before the second failure go on.
- A torrent of the group is not meant: its parts do not come from a Usenet server.

What else failed by the moment, such as a file the indexer did not give, rests for 12 hours as before, and the night goes by that now too. The list of a title says
until when a release rests.

Tests: `a_torrent_no_peer_answered_for_is_not_taken_again_from_any_indexer`, `a_missing_film_does_not_take_a_dead_torrent_from_another_indexer`,
`two_torrents_of_one_name_are_told_apart_by_their_hashes`, `a_torrent_with_one_seeder_comes_after_the_others_of_its_quality`,
`after_two_incomplete_posts_of_a_group_the_others_of_its_season_come_last_in_their_quality`.

### What a name says of the dub

Before anything is fetched only the name is there. It is read in one place for the night, season packs, what is missing with dual audio
preferred or required, the newest releases, file rules and the list a person sees. Below: a title made in Japanese, and a library that takes English.

| Shape | Read as | Has the dub |
|---|---|---|
| `DUAL`, `Dual-Audio`, `Multi-Audio`, `MULTi`, and no language | The original and one that is not named | Yes |
| The same with `ENGLISH`, `ENG`, `JA+EN`, also beside others (`MULTi.FRENCH.ENGLISH`) | The dub is named | Yes |
| The same with only `JPN` | The original is named, the other is not | Yes |
| `German.DL`, `GER.DL`, `German.ML` | German and the original | No |
| `iTALiAN.MULTi`, `MULTi.VFF`, `PL.DUAL`, `DUAL.PL`, `LATINO.DUAL`, `DUAL.PT-BR`, `Dual Áudio`, `MULTi.CZ.SK`, `Hindi.DUAL` | The named ones and the original | No |
| `DUAL.Hindi.English` | Two sounds, and neither is the original | No |
| `MULTi.VOSTFR`, `VOSTFR.MULTi` | French and the original, as French releases write it | No |
| `VOSTFR`, `Multi-Subs`, `MSubs`, `ENG.SUBS`, `SUB.ITA.ENG` | Subtitles only | No |
| `WEB-DL`, `TV-DL`, and `DL` without German in the name | A download, no second sound | No |
| `JPN` alone | The original alone | No |
| `DUBBED`, `English Dub` | The dub alone; the original may be gone | Only for what is missing, and not where dual audio is required |

Where two meanings are possible:

- `DL` means two languages only in German names, so it counts only where German is named, and never after `WEB`, `TV` or `HDTV`.
- `MULTi` without a language is mostly French, but also used for English. It counts: one download too many is found out at the import, a dub that
  is passed over is not. It is no match for the word `Dual Audio`, so a release that says that goes first where it is preferred.
- Two letters such as `PL`, `ES` or `DE` are a language only in a row with a word for the sound. `iT` never is: `iT.WEB-DL` is a shop.
- `JPN.ENG.SUBS`: the word for subtitles belongs to the language before it, unless one follows it (`ITA.ENG.SUB.ITA`).

Tests: `a_dub_counts_only_in_a_language_that_is_wanted`, `a_dub_in_another_language_counts_where_that_is_taken`,
`short_forms_count_only_beside_a_word_for_the_sound`, `a_night_takes_no_dub_of_another_language`, `no_season_pack_in_another_language_comes_for_the_dub`,
`a_missing_film_that_must_have_the_dub_takes_none_of_another_language`, `a_missing_film_that_prefers_the_dub_does_not_prefer_another_language`.

## Every case in which a file goes

The search by itself never deletes or moves anything. It starts a download, and the file there stays. **The import** is the one
place where a file is replaced, and all of this must hold there, looked at again at that moment:

| # | Must hold, or the old file stays | Test |
|---|---|---|
| 1 | Nobody watches it, and no device is fetching it. Else the import waits and looks again after ten minutes. This holds for **every** import, also by hand | `a_file_somebody_watches_is_not_replaced_until_they_stop` |
| 2 | Somebody who asked for it has not watched it yet. Nobody asked: nobody has watched it | `what_everybody_has_watched_is_not_replaced` |
| 3 | The new file opens and was **read to its end** without an error | `a_broken_file_never_takes_the_place` |
| 4 | For a dub: the new file really has it, by its own tracks | `a_release_that_only_says_it_has_the_dub_is_refused` |
| 5 | It loses no sound: what the file there begins with, the title's own language, and a dub it has | `the_original_sound_is_never_lost`, `an_upgrade_never_loses_the_dub` |
| 6 | It has subtitles if the file there has some | `a_file_without_subtitles_does_not_replace_one_with` |
| 7 | Its quality is in the quality profile, and its picture is as large as the name says. Only a dub may come with a lower quality of the profile than the file there | `a_dub_is_never_below_what_the_library_allows` |
| 8 | It is as long as the file there (95 %) | `a_shorter_file_does_not_replace_a_whole_one` |
| 9 | No file rule is against it | as before (`file_rules.rs`) |
| 10 | The person did not say "good enough" meanwhile, the file there still misses what was looked for, and for `words` the setting is still on | `good_enough_ends_the_search_and_stops_a_download` |
| 11 | The old file holds no other episode that still needs it. Else it stays for that one. This holds for every import | `a_file_with_two_episodes_stays_for_the_other_and_one_night_has_a_limit` |

A check that could not be made says nothing about the release: when ffprobe or ffmpeg does not start, runs out of time on a busy machine,
is ended by a signal or crashes, the old file stays, the release is not refused, and the import is tried again. After the last try its release
is kept off for 12 hours, and only the third time for good; the files of the download stay. What breaks off while the server stops is no try.
Tests: `a_file_that_could_not_be_checked_is_not_refused`, `a_program_that_did_not_end_by_itself_refuses_no_file`,
`a_file_that_could_never_be_read_to_its_end_is_kept_off_for_a_while_only`, `what_fails_while_the_server_stops_was_no_try`.

Then the new file is put in its place and recorded, **and only then** the old one goes: to `.alphareign-replaced` in its library, for 30 days,
in every library and for every reason. So does a file that a season pack replaces by a better quality. Only what a person replaces
by a release chosen by hand is deleted at once, as before. Tests: `the_old_file_goes_last_and_is_kept_aside`,
`a_better_quality_keeps_the_old_file_for_a_while_too`, `a_dub_in_the_newest_releases_comes_for_a_file_on_disk_also_just_in_time`.

Not touched by the night: files of a case of a file rule (the rule searches), files of a release chosen by hand, and albums.

Cases from before, which stay as they are: a watched just-in-time file after its delay, room made on a full disk, a file rule's
replacement, a release or a file chosen by hand, a season pack with a better quality, a title or library removed by a person.

## Putting an old file back

Activity, Night search lists the files that were replaced and are still kept, by title, whatever replaced them. For a title, or for one episode
of it, the old file goes back to its place:

- The file that is there now is kept for 30 days in turn, so this can be taken back too (*Undo*, for each episode by itself), and then the
  search goes on as before.
- **The search ends**: the file is "good enough" then, and a file rule leaves it alone. For a whole title this holds for every file it has now. What
  is missing is still looked for, and *Look again* starts the search again.
- A season pack for other episodes does not replace it either, whatever its quality.
- While somebody watches the file that is there, it is refused with that reason. So it is when another file is at its old place.
- A file of two episodes comes back for both. When the file there now also serves an episode that had another one before, it stays for that one.
- The list ends with the file: after 30 days, or earlier on a full disk. A title that was moved to another library since is not in it.

Files that were replaced before this version are in the same folder but not in the list: where they came from was not noted.

Tests: `an_old_file_is_put_back_and_the_search_for_it_ends`, `a_title_is_put_back_with_all_its_episodes`,
`a_kept_file_of_two_episodes_comes_back_for_both`,
`an_old_file_is_not_put_back_while_somebody_watches_or_when_it_is_gone`.

**A file that has the name of the new one** changes places with it: it gets a second name among the kept files, and the new one takes its name in one step. If
something fails, or the server is killed in between, the old file is there, the download has its own again, and the import is done anew. Only on a disk that knows
no second names is there a moment without a file, which the next start mends. Where the two have different names, the new file is there before the old one goes.
The new file comes into the library under a hidden name, which is written down before it is made. What a kill leaves there is removed by the next start, or by the
import that is done again: only a name that was written down, and only while the file of the download it was made of is there, by its size and date. If that is gone, the
hidden file is the last copy, and stays.
Tests: `an_import_that_is_broken_off_leaves_the_file_from_before_and_is_done_again`, `a_switch_that_goes_well_on_every_kind_of_disk`,
`a_kill_before_the_switch_is_written_down_leaves_nothing`, `a_kill_while_a_file_comes_in_beside_another_name_leaves_nothing`,
`the_last_copy_of_a_new_file_stays_also_under_a_hidden_name`.

**A kept file is never written over.** Its name is free when it is chosen: on the disk, with every ending and its subtitles, and in the records, as a file can be away
for the moment. And the step that lays the file there fails when something is there. That failure is never taken for a disk without second names. The same holds for
every new name a file gets in a library: by a rename, by putting one back, by a move to another library and by a conversion. Files of one day with one name get the
time added, and a number in the same second.
Tests: `quick_rounds_keep_every_file_and_never_leave_none`, `a_name_that_is_taken_among_the_kept_files_is_never_written_over`,
`a_very_long_name_is_kept_as_often_as_any_other`, `a_file_nobody_knew_is_kept_when_a_new_one_gets_its_name`.

**A file that gets a name nothing has** is written down with that name before (`file_part`), and the line goes in the transaction in which the database learns of the
file, its episodes, and, with the last file, the end of the download. After a kill before that, the next start takes the file back to the download, and the import is
done again for what is not in place yet. After a kill behind it, the next start does what is left: the subtitles go beside the video (`file_beside`), and an old file
with another name goes to the kept ones (`file_old`). When the library is away just then, the download waits for it.
The name the file came from is written down in that transaction too, and goes last: so a file that was put in by hand has one name in the library afterwards, not two.
Tests: `a_file_put_in_by_hand_and_killed_at_any_step_has_one_name`, `a_new_film_survives_a_kill_at_every_step`, `a_pack_survives_a_kill_at_every_step_of_every_file`,
`a_better_film_with_another_name_survives_a_kill_at_every_step`, `a_better_film_with_the_same_name_survives_a_kill_also_when_nothing_is_kept`,
`a_file_imported_by_hand_is_where_it_was_after_a_kill`, `a_download_waits_when_its_file_is_in_a_library_that_is_away`.

**Several files at once** change their names together (`file_move`): a title that is renamed, a file that is put back by hand, a title that goes to another library,
and the tracks of an album. All of it is written down before the first name changes, and there is one rule. Until the database knows the new names, an error or a
kill takes everything back, from the last name to the first, and the work can be done again; a rename goes folder by folder and file by file, and each of those is one
such work. From the moment the database knows them, the next start only clears away what is left. What goes to another disk is copied under a hidden name first, and
the file it was made of goes at the very end, so at no moment there is none. Nothing is written over in either direction, and what is not what was written down, by its
size and date, stays. Files that are being moved are not moved by another work at the same time. A track of an album that has the name of a new one waits among the
kept files until the new ones are known, and goes then; a file nobody knows that has such a name is kept for the 30 days.
Tests: `two_files_that_change_places_under_one_name_are_as_before_or_done_after_a_stop`, `a_rename_that_is_stopped_at_any_step_is_as_before_or_done`, `a_put_back_that_is_stopped_at_any_step_is_as_before_or_done`,
`a_title_on_its_way_to_another_library_that_is_stopped_at_any_step_is_as_before_or_done`, `an_album_that_is_stopped_at_any_step_is_as_before_or_done`,
`an_album_of_a_torrent_that_is_stopped_at_any_step_is_as_before_or_done`, `files_that_are_being_moved_are_not_moved_by_another`, `an_album_writes_over_nothing`, `a_subtitle_whose_name_is_taken_stays`.

**What a Mac lays beside a file** on some disks (`._film.mkv`, `._film.en.srt`) is no video, no subtitle and no track, wherever the files of a folder are listed: in a
download, when a library or the folder of a title is looked through, and when a file takes its subtitles along. Tests: `what_a_mac_lays_beside_files_is_none_of_them`,
`what_a_mac_lays_beside_a_video_is_none`.

**A library entry that is only a symbolic link to the download** stays as it is: the import is refused before anything changes, so the file is not lost (`a_link_to_the_file_that_comes_in_is_left_alone`).

**The kept files of a title that goes to another library go along**, with their subtitles, into the folder of the same day there. So *Put back* works where the title
is now, they are deleted on the day they would have been, and the library the title left can be removed. Those of a takeover stay until that is *Done*, and 30 days
more, in the new library too. To another disk they are copied, which takes their room there. Test: `kept_files_go_along_to_another_library`.

## What keeping the old files costs

For 30 days a replaced file takes its room **beside** the new one. So the room it costs is the size of everything that was replaced in the last
30 days, and it stops growing after that.

| Replaced | Kept at the same time, at most | Episodes of 1.5 GB | Films of 10 GB |
|---|---|---|---|
| 60 files each night, the limit of the setting | 60 × 31 = 1,860 files | 2.8 TB | 18.6 TB |
| 5 files each night | 155 files | 233 GB | 1.6 TB |
| 100 episodes once, such as the dub of a long show | 100 files | 150 GB | |

A dub adds a sound track, so the new file is mostly somewhat larger too. While a torrent still seeds the old file, it is on the disk once, not
twice, and costs nothing more until the seeding ends. The room is never filled by this: a night takes at most a tenth of what is free, so each
night brings less as the disk fills. A lower `nightly.most_files` lowers the most it can come to.

**When the disk is full** these files go before their time: as soon as a disk has less free than *Minimum free space*
(`storage.min_free_gb`), looked at every five minutes, the oldest go first, of all libraries on that disk and only as many as it takes. Only when
none is left are watched files of just-in-time libraries deleted early, as before. They go too when a download waits for room and would fit
without them, so that what is kept holds nothing up, except a season pack for the dub. *Most space the libraries may take* does not count them.

Tests: `on_a_full_disk_replaced_files_go_before_anything_else`, `replaced_files_go_the_oldest_first_and_no_more_than_it_takes`,
`replaced_files_go_for_a_download_only_when_that_lets_it_in`.

## What stops the same item from being fetched again and again

1. Once its file meets the wish, by its own tracks, it is no candidate. Nor is it while a download is on its way.
2. A release is taken once for an item (`release.grabbed_at`), whatever became of it.
3. One that was refused at the import is blocked for the item **by name**, at every indexer. After three, the search for a better file
   of this item ends until a person clears the blocklist.
4. At most **three** downloads in 30 days to better one file, also when they failed, and so when the night took the next best one. Two failures
   within an hour hold it for six hours: the night goes on with the other episodes.
5. "Good enough" ends it at once.

Test: `the_same_item_is_not_fetched_again_and_again`.

## The report

Activity, Night search: each run with what was looked for and why, what was found and what became of it, and what is still missing with the
reason. When a night ended because of its limit, it says so, and how many things were not reached. Of those only
what is missing or lacks the dub has a row: the others can be many hundred. Each download that failed is listed with its reason at the episodes it was
for, beside what came instead, and the sentence above says when the disk or the hours had room for fewer files than the setting. Below it, the old files that can be put back. 30 nights are kept. A search that finds nothing writes nothing to the history.

## Not done

- A season pack is taken only for the dub and for missing episodes, not for a better quality, the preferred list or the codec alone.
- A pack by torrent is judged when it is whole, not by its first episode as those of the file rules are.
- The date of a film's release for home is not used; it is searched for from its release date.
