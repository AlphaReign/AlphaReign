# The nightly search, and every way it can replace a file

Once a night AlphaReign looks for everything that was asked for and is not there, and for a better file where one on disk
does not meet a wish of its library or title. This page was written before it was built; the tests named here hold it.

## What is looked for

| Why | What | Since |
|---|---|---|
| `missing` | Every requested film, episode and album without a file that has aired or come out | The retries after 15 minutes, 1, 6 and 24 hours stay as they are; the night neither starts nor moves one |
| `dub` | Files without the dub, where dual audio is preferred or required; also just-in-time, while the file is not watched | New |
| `words` | Files whose release has nothing of the preferred list, or lacks a required word | New, and **off** unless the setting `nightly.words` is switched on; only where the quality profile allows upgrades |
| `quality` | Files below the cut-off of their quality profile | Was 10 files every 6 hours |
| `group` | Episodes of another release group than their season | Was 5 every 6 hours |

- **The time** is a setting (`nightly.hour`, 2 o'clock; the quiet hours are 1 to 5). A server that was off then catches up within
  six hours. Six hours after the start the run ends; what was not reached is first in line the next night.
- **Limits:** one search at a time, each indexer with its usual pause. The night uses **at most half** of an indexer's searches
  for the day, so that the day has the rest. Of missing items and files on disk, two and one are taken in turn. At most 20
  better files are fetched in one night (`nightly.most_files`), so that a new wish does not fetch a whole library at once.
- **Newest releases** are read every 15 minutes as before, and now also bring a dub for a file on disk. That costs no search.
- **Films that are not out** have their details refreshed once a day (was every two days).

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

- The file that is there now is kept for 30 days in turn, so this can be taken back too.
- **The search ends**: the file is "good enough" then, and a file rule leaves it alone. For a whole title this holds for every file it has now. What
  is missing is still looked for, and *Look again* starts the search again.
- A season pack for other episodes does not replace it either, whatever its quality.
- While somebody watches the file that is there, it is refused with that reason. So it is when another file is at its old place.
- A file of two episodes comes back for both. When the file there now also serves an episode that had another one before, it stays for that one.
- The list ends with the file: after 30 days, or earlier on a full disk.

Files that were replaced before this version are in the same folder but not in the list: where they came from was not noted.

Tests: `an_old_file_is_put_back_and_the_search_for_it_ends`, `a_title_is_put_back_with_all_its_episodes`,
`a_kept_file_of_two_episodes_comes_back_for_both`,
`an_old_file_is_not_put_back_while_somebody_watches_or_when_it_is_gone`.

## What keeping the old files costs

For 30 days a replaced file takes its room **beside** the new one. So the room it costs is the size of everything that was replaced in the last
30 days, and it stops growing after that.

| Replaced | Kept at the same time, at most | Episodes of 1.5 GB | Films of 10 GB |
|---|---|---|---|
| 20 files each night, the limit | 20 × 31 = 620 files | 930 GB | 6.2 TB |
| 5 files each night | 155 files | 233 GB | 1.6 TB |
| 100 episodes once, such as the dub of a long show | 100 files | 150 GB | |

A dub adds a sound track, so the new file is mostly somewhat larger too. While a torrent still seeds the old file, it is on the disk once, not
twice, and costs nothing more until the seeding ends. A lower `nightly.most_files` lowers the most it can come to.

**When the disk is full** these files go before their time: as soon as a disk has less free than *Minimum free space*
(`storage.min_free_gb`), looked at every five minutes, the oldest go first, of all libraries on that disk and only as many as it takes. Only when
none is left are watched files of just-in-time libraries deleted early, as before. They go too when a download waits for room and would fit
without them, so that what is kept holds nothing up. *Most space the libraries may take* does not count them.

Tests: `on_a_full_disk_replaced_files_go_before_anything_else`, `replaced_files_go_the_oldest_first_and_no_more_than_it_takes`,
`replaced_files_go_for_a_download_only_when_that_lets_it_in`.

## What stops the same item from being fetched again and again

1. Once its file meets the wish, by its own tracks, it is no candidate. Nor is it while a download is on its way.
2. A release is taken once for an item (`release.grabbed_at`), whatever became of it.
3. One that was refused at the import is blocked for the item **by name**, at every indexer. After three, the search for a better file
   of this item ends until a person clears the blocklist.
4. At most **three** downloads in 30 days to better one file, also when they failed. Two failures within an hour hold it for six hours.
5. "Good enough" ends it at once.

Test: `the_same_item_is_not_fetched_again_and_again`.

## The report

Activity, Night search: each run with what was looked for and why, what was found and what became of it, and what is still missing with the
reason. Below it, the old files that can be put back. 30 nights are kept. A search that finds nothing writes nothing to the history.

## Not done

- A season pack is not taken for the dub of files on disk, only single releases: a pack would fetch a whole season for the
  episodes that lack it.
- A release that says it is *dubbed* only, without the original sound, is not fetched for a file that has the original.
- The date of a film's release for home is not used; it is searched for from its release date.
