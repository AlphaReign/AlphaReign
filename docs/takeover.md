# Moving over from Plex, Sonarr and Radarr, and every way it could change something

Somebody has a library that Sonarr and Radarr look after and Plex or Jellyfin plays. They want to move to AlphaReign without losing a file, a
watch mark or a rule. That happens in four parts, which can be released one after the other:

| Part | What it does | Writes to a file | State |
|---|---|---|---|
| 1. Import | Files, titles and watch marks become known to AlphaReign. Nothing else happens with them | Never | First |
| 2. List | Shows what AlphaReign would do with them: its rules beside theirs, and the result for each file | Never | Later |
| 3. Go | Does what the list says, after one yes | Yes, only what the list shows | Later |
| 4. Done | Says when the old apps are not needed any more | Never | Later |

Each part is useful alone. After part 1 a household can watch everything in AlphaReign, while the old apps go on as before.

Nothing is ever written to Plex, Jellyfin, Sonarr or Radarr. Every call to them in all four parts is a read, with two exceptions that exist today and
stay: asking Plex or Jellyfin to look at a library again after AlphaReign changed a file in it, and *Play on Plex*, which is a link.

---

# Part 1: the import

## Where things come from

| What | From | Why from there |
|---|---|---|
| Files | The library folders on the disk. Never from an app | What is not in a folder AlphaReign sees cannot be played by it. An app is not asked for a file, only which title a file is |
| Which title a file is | Sonarr and Radarr, then Plex and Jellyfin, by their ids for that file; else its name, as *Find files* does | Ids do not guess. A name does |
| Titles without a file | Sonarr and Radarr | They keep titles they wait for. Plex and Jellyfin only know what they play |
| Watch marks, where somebody stopped, how often, and when | Plex and Jellyfin, for each person who is linked to an AlphaReign account | |
| The day a file was added | The earliest day one of the apps gives, else the date of the file | The folder scan used the day of the scan |

An app may see the same folder under another path (`/data/tv` there, `Series` here). Files are therefore tied by the end of their path: the file name and
at least the folder above it, or the file name and the same size. Nobody has to enter a path.

Sonarr counts seasons and episodes as releases do, which is not always how TMDB counts. For its files the other order of TMDB is therefore tried first; for Plex,
Jellyfin and names TMDB's own.

## Steps

1. **Preview.** A job reads the apps and the folders and writes down a plan. Nothing but that plan is written.
2. **Import.** After *Import*, a job carries out the plan line by line. Each line is checked again when its turn comes.
3. **Report.** The plan with what became of each line. It stays until the next import, and the last ten are kept.

Importing again is the same: a new preview, which says what changed since.

## Hands off

What came by the import is **left alone** until its takeover (part 3). One place decides that: the view `hands_off` in the database, asked through
`ar_db::hands_off`. Three things put an item in it:

| Mark | Set for | Covers |
|---|---|---|
| Title | A title that is new by the import, or that was here with no file, no open request and no download | All its items, also missing ones and episodes that air later |
| Item | An item of a title AlphaReign looks after already, whose file came by the import | That film or episode only |
| Library | A library the import took files from | Nothing by itself. A file that *Find files* finds there later gets the mark too, since the old app put it there |

**A proposal of #255 is not followed here.** It wanted a mark on the library or the title. A library can hold titles of both kinds, and a title can have
files from both, so a mark on the library would either stop rules that are in place or leave imported files open to them.

Everything that can change a file asks, and is refused or passes over it:

| What could change a file or fetch one | Where it asks | Test |
|---|---|---|
| A request, for the title or for episodes, and the approval of one | `request_title_scoped`, `request_episodes`, `approve_request`: refused with the reason | `a_title_left_alone_cannot_be_requested` |
| Anything that makes a missing item wanted: requests, the look every few minutes, searches by hand, a file that is gone | `Lifecycle::transition`, the only way to *wanted* | `nothing_makes_a_missing_item_of_it_wanted` |
| A search, a release taken by hand, the newest releases, a season pack that would bring it along | `search_once`, `grab_release`, `tie_pack` | `no_search_and_no_release_is_taken_for_it`, `a_season_pack_does_not_bring_it_along` |
| The look at the newest releases, which also waits for what was given up before | `poll_feeds` leaves it out of its list | `no_search_and_no_release_is_taken_for_it` |
| The nightly search: missing, dub, words, quality, group | The query of each, and `may_better` | `the_night_passes_over_it` |
| Any import of a download over it, also a pack and one by hand | `place_file`, the only place that puts a video in a library | `no_download_takes_the_place_of_its_file` |
| The delete delay of just-in-time | `sync_jit_watch_state`, `sweep` | `a_just_in_time_library_deletes_nothing_of_it` |
| The clean-up for space | `make_room` | `no_room_is_made_with_it` |
| Deleting by hand: the file, or the title with its files | `unlink_files`, `remove_title` | `it_cannot_be_deleted_by_hand` |
| A file that is gone from the disk: its subtitles were deleted with it, and its empty folder | `forget_vanished_files` only notes it, and touches nothing on the disk | `a_file_the_old_app_replaced_leaves_what_lies_beside_it` |
| Renaming, moving to another library, making its folders | `rename_plan`, `rename_apply`, `move_title`, `make_title_folders` | `it_is_not_renamed_or_moved` |
| Converting, and versions beside the file | `items_to_convert`, `convert_item`, every insert in `media_version` | `it_is_not_converted_and_gets_no_version` |
| File rules, for new files and for those that are there | The query of the rules, `open_case` | `file_rules_pass_over_it` |
| Putting back a file that was replaced before the import | `put_back_kept` | `no_kept_file_takes_its_place` |
| Subtitles written beside it, or deleted | The subtitle search and its *wrong* button | `the_wanted_languages_are_fetched_once_and_the_best_match_is_taken` |
| Telling AniDB what was watched or is on the disk | `anidb_identify` leaves it out | `nothing_of_it_is_told_to_anidb` |
| A file that *Find files* finds later in a library the import took files from | It gets the mark as well | `a_file_found_later_in_an_imported_folder_is_left_alone_too` |

A person who presses a button gets the reason: "*Title* came with the import and is left alone until its takeover." That holds for an admin as well. Until
then the old app is where it is changed. The page of such a title says so, and does not offer what would be refused
(`the_page_of_a_title_says_that_it_is_left_alone`). Playing, resuming, marking as watched, downloads to a device, the small pictures while seeking and reading the
tracks of a file go on as for any title: they write to AlphaReign's own folders, not to the library.

**The way out before part 3**: removing the library from AlphaReign forgets its titles and leaves every file where it is, as today
(`a_library_that_is_removed_leaves_its_files`).

## Files

| Way a file could be changed or lost | What prevents it | Test |
|---|---|---|
| The import moves, renames or rewrites it | It only reads names, sizes and dates | `files_stay_as_they_are_and_keep_their_date` |
| A file is tied to the wrong title | Ids go before names. Two files that fit one path equally are both left out and listed | `an_id_goes_before_a_name`, `two_files_of_one_name_are_not_guessed` |
| A film or episode that has a file gets a second one | It keeps the one it has, and the other is listed | `an_item_with_a_file_keeps_it` |
| A download for it is on its way | It is left out and listed | `an_item_that_is_being_fetched_is_left_out` |
| The title is in another library than the folder of the file | It is left out and listed: AlphaReign looks for files in the library of their title | `a_file_of_a_title_in_another_library_is_left_out` |
| A file that could not be matched is written over by a later download | In a library the import took files from, a file AlphaReign does not know is never written over | `an_unknown_file_is_never_written_over` |
| The disk is not there, and every title is seen as deleted | A folder that is missing or empty stops the import before the first line | `a_folder_that_is_not_there_stops_the_import` |
| The old app replaced or renamed the file since | The next import takes the new one in its place. Nothing is deleted | `a_file_replaced_by_the_old_app_is_followed` |

## Watch marks

An imported mark is **history**: it shows that somebody has seen something, and when, and it starts nothing.

AlphaReign protects a new file from an old mark by comparing the viewing with the day the file was added. With the files' own dates that would not hold any
more: a file of 2019 that was watched in 2020 would look like one that may go. So a mark of the import carries a sign of its own, and its date is not asked.

| Way a mark could be lost or do harm | What prevents it | Test |
|---|---|---|
| An old mark starts the delete delay | History does not count for a request that was there before it, nor for *everybody has watched it* | `an_old_mark_starts_no_delete_delay` |
| An old mark moves a request on, and the next episodes are fetched | The same | `an_old_mark_fetches_nothing` |
| A request made later ignores what was seen | For a request made after the import, history counts as every other mark does | `a_later_request_goes_on_where_the_person_was` |
| An older mark takes the place of a newer one | A mark in AlphaReign stays as it is when it is as new or newer | `an_older_mark_never_replaces_a_newer_one` |
| An older point to resume takes the place of a newer one, or comes back after the end was watched here | It is only taken when it is newer than both | `an_older_resume_point_never_replaces_a_newer_one` |
| A mark is taken back because the app no longer has the item | History belongs to no server. And the look at played marks every minute now takes a mark back only when the server still has the item and says it is not played | `a_mark_stays_when_the_server_no_longer_has_the_item` |
| A big library is listed every minute for an item that is gone for good | The whole library is listed only when a mark is missing that was not missing at the last look, and for the same ones once a day. After an answer that could not be read, an hour later | `the_whole_library_is_listed_only_when_another_mark_is_missing`, `the_same_missing_items_are_asked_about_once_a_day` |
| A mark that was taken off in AlphaReign comes back with the next import | What the app said last is remembered. Only something newer comes in | `a_mark_taken_off_here_does_not_come_back` |
| Marks go to the wrong person | Only linked accounts are read, each with its own id or its own sign-in. Nobody is matched by name | `each_person_gets_their_own_marks` |
| A viewing after the import is seen as history | A newer viewing, or *Mark as watched*, makes it a mark like every other | `a_viewing_after_the_import_counts` |
| The look every minute reads old marks as new while the import is not finished, or for a person linked later | It waits while an import runs. For what is left alone, a viewing from before the import is history | `the_look_every_minute_reads_old_marks_as_history` |

- **How often** something was played is kept beside the mark (`play_elsewhere`) and is not mixed with AlphaReign's own record of plays, which has a
  device and a length for each. With two servers the higher number counts: many people copied their marks from one to the other.
- **Watched, and begun again**: Plex gives one date for both. The point to resume gets it, and the mark is one second older, so that the title shows up
  under *Continue watching* (`watched_and_begun_again_shows_up_to_go_on_with`).
- **No date**: Jellyfin has none for some marks. Then the day the item was added there is taken, and only when nothing was said about it before
  (`a_mark_without_a_date_gets_the_day_the_item_was_added`).
- **Favourites and the watchlist** of #163 are not in this part. AlphaReign has no favourites yet, and a watchlist would be a request, which this part must
  not make.

## What is there already

| What | What happens | Test |
|---|---|---|
| A library | Not changed: name, quality, just-in-time, preferences and the default stay | `what_is_there_already_is_not_changed` |
| A title | Not changed, and stays in its library. Missing files may be added to it | The same |
| A request | Not changed. None is made and none is closed | The same |
| A setting | Not changed | The same |
| A folder with files of an app that is no library yet | A new library, which keeps its files. It becomes the default only where there is none of its kind. It is tied to the library of Plex or Jellyfin that shows the folder, so that what is watched there later keeps coming in | `a_folder_without_a_library_gets_one` |
| A file AlphaReign knows | Nothing, also not its date. It is not put under *left alone* when AlphaReign looked after it before | `a_file_known_before_stays_under_its_rules` |

## Breaking off, and a second run

| What | How | Test |
|---|---|---|
| The server stops in the middle | Each line is finished or not begun. The job goes on with the first that is open | `an_import_that_was_broken_off_goes_on` |
| An app does not answer during the preview | The preview fails and names the app. No half plan can be imported | `an_app_that_does_not_answer_stops_the_preview` |
| A line cannot be carried out any more | It is listed with the reason, and the others go on | `what_changed_since_the_preview_is_listed` |
| Nothing changed at the source | The preview says so, and there is nothing to import | `a_second_run_changes_nothing` |
| Two at once | The second is refused | `only_one_import_runs` |
| *Stop* during the preview | There is no plan, and nothing to import | `a_preview_that_is_stopped_writes_no_plan` |
| The job runs once more for an import that is over | It does nothing | `a_job_for_a_run_that_is_over_does_nothing` |
| Something does not match, and nobody hears of it | Every title, file and mark that is left out has a line with the reason | `the_preview_says_what_does_not_match_and_why` |
| Somebody who is no admin starts or reads an import | Refused | `only_an_admin_sees_and_starts_the_import` |
| The page starts an import without its preview, or two | Refused, and no job is made | `a_preview_is_started_read_carried_out_and_stopped_from_the_page` |
| The preview writes something | It writes its plan only | `the_preview_writes_nothing_but_its_plan` |
| An app is written to | Only reads are sent | `the_apps_are_only_read` |

## Together with what exists

| What exists | After this |
|---|---|
| **Find files** | Stays. It takes a file's own date now too (#154), and marks what it finds in an imported library as left alone. The import uses the same code to match by name |
| **Titles from Sonarr, Radarr and Shoko** | Stays, for somebody who starts anew and wants the list, not the files. *Import as requested* passes over titles that are left alone, and says so (`a_title_left_alone_is_not_requested_from_the_list_of_sonarr`) |
| **The look at Plex and Jellyfin every minute** | Stays and goes on after the import, so that what is watched there keeps coming in. It no longer takes back a mark only because the item is gone |
| **An account that is linked without an import** | As before: for a series in progress, marks read from the server move the request on. That was built on purpose, and this part does not touch it |
| **No files from Plex and Jellyfin** (decided in December) | Still so. They only say which title a file is and who watched it |
| Shoko | Not a source of this import. Its files are matched by name, or by Sonarr and Plex where those know them |
| Music | Not part of it. *Find files* does that |

Nothing is replaced.

---

# Part 2: the list

Shows, before anything happens, what AlphaReign will do with what was imported. It reads the old apps' rules and runs AlphaReign's own decisions over the files. It starts nothing: that is part 3.

**How it is made.** AlphaReign copies its database into a file of its own, and in that copy the takeover has already happened: nothing is left alone any more, and the rules are as they were chosen. The
functions of the real run then say what they would do there. They work on the copy, so nothing they write reaches the real database, and no job that they ask for ever runs. Where a function decides and
does in one, the two are taken apart, and both sides call the same decision. The copy holds passwords as the database does, lies beside it with the same rights, and goes when the list is ready, or at the next start.

**What it shows**, from above: first in plain words how many files stay as they are, are renamed, moved, converted, looked for in better quality, fetched and deleted, with GB. Then the rules side by side. Then
the files, by library and title, each with the rule that causes it. A file can have more than one line: renamed, and looked for better.

**Rules side by side**: for each, theirs, ours, and *the same*, *differs* or *not in AlphaReign*. Where they differ and AlphaReign can do both, there is a choice.

| Rule | Theirs | Ours | Chosen beforehand |
|---|---|---|---|
| Quality profile, with its cut-off, upgrades and the scores of its custom formats | Becomes a new profile, for the titles that use it there | The profile of the library | Theirs, and it says what could not be taken over. Ours, when nothing would pass any more without that |
| What the app looks out for: monitored titles and seasons | Becomes requests of the person who makes the list; what is missing is fetched | Nobody asks for anything | Theirs |
| Names of files and folders | They stay | AlphaReign's | Ours |
| A library that is just-in-time | Its files are kept | They are deleted once everybody who asked has watched them | Theirs: nothing is deleted |
| Size limits for each quality, language of a profile, root folders, series type, tags | Shown | The nearest there is, or *not in AlphaReign* | No choice |
| The search for a dub, rules for files, conversion, looking for better at night | Not there | Shown | No choice |

A quality or condition is taken over only when it means the same here. A custom format that cannot be taken over whole is not taken over at all, and is named. Ours takes one list of qualities, so two
that are equally good there have an order here; the cut-off is then the lesser of them, so that neither is replaced.

| Rule | Test |
|---|---|
| The list asks the same functions as the real run. None has a second copy of a decision | `the_list_and_the_run_decide_the_same` |
| Nothing starts from it, and it writes nothing but itself. The old apps are only read, no indexer is asked, and the copy is gone afterwards | `the_list_writes_nothing` |
| Nothing that deletes is chosen beforehand. For a just-in-time library it says first how many files would go | `deleting_is_never_chosen_beforehand` |
| A show that was watched to its end counts among them, though nothing is left to ask for | `a_show_watched_to_its_end_is_counted_among_what_goes` |
| A file that waits only for the delay, or for its season, before it is deleted counts as deleted | `what_waits_to_be_deleted_counts_as_deleted` |
| Marks from before the import delete nothing, also where just-in-time is chosen | `history_deletes_nothing_in_the_list` |
| A rule taken over makes a new profile. One that is there, and is used by other libraries, is not changed | `taking_a_rule_over_changes_no_profile_in_use` |
| What means something else here is not taken over, and is named | `what_cannot_be_taken_over_is_named` |
| A title that AlphaReign looked after before keeps its own rules, also when a file of it came with the import. Is it just-in-time, that file stays left alone until just-in-time is chosen | `a_title_of_alphareign_keeps_its_rules` |
| What the app does not look out for is not asked for, and what it has in a folder AlphaReign does not see neither | `only_what_the_old_app_waits_for_is_fetched` |
| Two names that would become one are held back, and the line says so | `a_name_that_is_taken_is_held_back` |
| Files nobody has read yet are counted, as they could still be converted or lack a dub | `files_not_read_yet_are_named` |
| A large number of files to look for is shown as the nights it takes at the limits of the search at night | `many_better_files_are_shown_as_nights` |
| It warns while an old app still looks after the same files | `the_list_warns_while_the_old_app_is_at_work` |
| An app that does not answer is named, and nothing is decided in its name | `an_app_that_does_not_answer_is_named` |
| One list is made at a time, and it can be stopped. The one before stays to look at until the new one is ready | `one_list_is_made_at_a_time_and_can_be_stopped` |
| A copy that a stop of the server left is deleted at the next start, and the list is made then | `a_copy_that_a_stop_left_goes_at_the_next_start` |
| Once the takeover is over the same page shows every title with the rules of today, without choices. It says that files which are there get another name only by hand | `later_the_list_is_only_for_looking` |

**The page** is the card *What AlphaReign will do with your files* in the settings, under *Import*. Another choice changes nothing by itself: the list is made again with it. The last list stays
to look at, and a new import is named. There is no Go on it, and it says so.

**How long it takes:** ten thousand files of 1450 titles take about 6 seconds and 150 MB on a computer of today (`a_library_of_ten_thousand_files`, run by hand). A slow disk takes longer, and so does an old app that answers slowly.

**Where a proposal of #256 cannot hold:** it wants the exact upgrades in the list. Which better file there is only an indexer can say, and asking for a whole library would use up
its limit for weeks. So the list says what will be *looked for*, and why, and about how much; not what will be found.

---

# Part 3: Go (not built)

Carries out the list that was approved: all of it, or one library or title. It is the one yes of the takeover. Everyday work has none.

| Way something could be lost | What prevents it | Test, to be written with it |
|---|---|---|
| The list is not what is there any more | Each line keeps the size and date of its file. What differs is held back and shown again | `what_changed_is_held_back` |
| Something not in the list happens | Hands off ends for each title on its own, after its lines are done. Until then every guard of part 1 holds | `hands_off_ends_title_by_title` |
| A move breaks off | On the same disk a rename. On another a copy, compared byte by byte, and only then is the old one removed. The step is written down first, and the next start finishes or undoes it | `a_move_that_was_broken_off_loses_nothing` |
| A file is replaced by a worse one | The checks of the night search. The old one goes to `.alphareign-replaced` | `an_upgrade_passes_the_checks_of_the_night` |
| A replaced file is deleted after 30 days before anybody looked | Those of the takeover stay until *Done* and 30 days more, unless the disk is full. Then the Go pauses first | `kept_files_of_the_takeover_outlive_it` |
| Somebody is watching | That file waits | `a_file_somebody_watches_waits` |
| The disk fills up, or an indexer is asked too much | The limits that exist, and moves before downloads | `the_go_keeps_to_space_and_limits` |
| The old app changes the same files | No Go for a folder the old app still watches over | `no_go_while_the_old_app_is_at_work` |
| Plex shows nothing any more after a move | The page says first which folder Plex must look at. Then Plex is asked to look again. A mark is not taken back because the item is gone | `marks_stay_while_plex_finds_the_files_again` |
| A wrong decision | Moves and renames can be undone. A fetched file is undone with *Put back* | `a_move_can_be_undone` |

It runs in the background with progress, *Pause* and *Stop*, and goes on after a restart.

**Where a proposal of #257 needs more:** an app that does not answer may be switched off, or the network is down. AlphaReign cannot tell. So an app counts as out of the way when it
answers that the titles are not monitored, or when the person says that it is switched off. AlphaReign never switches it off itself.

---

# Part 4: done (not built)

| Rule | Test, to be written with it |
|---|---|
| *Done* is said only when every line of the list is done, nothing waits or failed, every linked person's marks are in, and each folder of the old apps is covered | `done_is_said_only_when_it_is_true` |
| Else it says *almost done*, with what is left and what to do about it | `almost_done_says_what_is_left` |
| Files that could not be matched count as left, until somebody says that they may stay as they are | `unmatched_files_are_named_before_done` |
| For Sonarr, Radarr and Shoko each: not needed any more, or what only it still does | `each_old_app_gets_its_own_answer` |
| Plex and Jellyfin may stay for good. Nothing tells people to remove them | `plex_may_stay` |
| AlphaReign removes nothing. It says how to switch the app off so that it does not delete the files | `done_removes_nothing` |
| The report stays readable: what was planned beside what was done | `the_report_stays` |
