# Moving over from Plex, Sonarr and Radarr, and every way it could change something

Somebody has a library that Sonarr and Radarr look after and Plex or Jellyfin plays. They want to move to AlphaReign without losing a file, a
watch mark or a rule. That happens in four parts:

| Part | What it does | Writes to a file | State |
|---|---|---|---|
| 1. Import | Files, titles and watch marks become known to AlphaReign. Nothing else happens with them | Never | Built |
| 2. List | Shows what AlphaReign would do with them: its rules beside theirs, and the result for each file | Never | Built |
| 3. Go | Does what the list says, after one yes | Yes, only what the list shows | Built |
| 4. Done | Says when the old apps are not needed any more | Never | Built |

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
| The title is in another library than the folder of the file, and is idle: no file, no open request, no download | The title follows its files into the library of that folder, and the preview says so for each. Its place from before is remembered, and it goes back there when the library of the import is taken away. If it has files in two old folders, it goes where most are, and the others are listed | `an_idle_title_follows_its_files`, `a_title_that_followed_its_files_goes_back_when_their_library_is_taken_away`, `a_title_with_files_here_and_there_goes_where_most_are` |
| The same, and it is not idle | The file is left out and listed: AlphaReign looks for files in the library of their title | `a_file_of_a_title_in_another_library_is_left_out` |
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
| One file holds two episodes, which is one item on Jellyfin, and only the first is marked | Both are. The point to resume goes with the first | `both_episodes_of_one_file_on_jellyfin_are_watched` |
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
| A title with a file, an open request or a download | Not changed, and stays in its library. Missing files may be added to it | The same |
| An idle title, such as one of a list that Sonarr or Radarr gave long ago | It follows its files, see *Files* above. From then on it is left alone | `an_idle_title_follows_its_files` |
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

## The old folders

The import makes a library for each folder that was none. In the list there is one choice for each of them: its files **stay in a library of their own**, or **go into one of the libraries that are here**. A library that an import made cannot be the goal of another one.

- Only a library of the same kind can be chosen (`only_a_library_of_the_same_kind_can_be_chosen`). One whose name fits too is chosen beforehand: `kids-movies` goes to *Kids Movies*. When none fits, or more than one does, the files stay (`an_old_folder_goes_into_the_library_of_its_kind_and_name`, `an_old_folder_can_stay_a_library_of_its_own`).
- The files get AlphaReign's names there, and the rules of that library count. They are shown beside the old ones, as for every library. If it is just-in-time, that is not chosen beforehand, and nothing is deleted that the list did not say (`the_rules_of_the_new_library_count_and_nothing_is_deleted_by_them_unasked`).
- A title whose place is taken there stays where it is, and the list says why (`a_title_whose_place_is_taken_stays_where_it_is`).
- **Renamed or copied.** The list tries it: it makes an empty hidden file in the one folder, renames it into the other, and removes it. On one disk, under one mount, that works: the files are *renamed*, at once and without any room. Else each file is *copied*, compared, and only then removed from the old folder. That holds for another disk, and also for two mounts of one disk in a container.
- **Room.** For copies the list says how much they need and what is free, without what is to stay free and what downloads still need. On one disk mounted twice that is the largest file, as each old one goes before the next is copied; files with a second name, such as seeding torrents, count in full, as they free nothing. When it does not fit, or AlphaReign may not write in one of the folders, Go is refused before it begins (`what_cannot_be_done_is_refused_before_anything_begins`).

To have them renamed, mount one folder above both: see *One mount above both folders*.

**The page** is the card *What AlphaReign will do with your files* in the settings, under *Import*. Another choice changes nothing by itself: the list is made again with it. The last list stays
to look at, and a new import is named. Nothing happens by it: *Go* is the card below. An opened title says what lies beside its files, and can be taken over alone.

**How long it takes:** ten thousand files of 1450 titles take about 6 seconds and 150 MB on a computer of today (`a_library_of_ten_thousand_files`, run by hand). A slow disk takes longer, and so does an old app that answers slowly.

**Where a proposal of #256 cannot hold:** it wants the exact upgrades in the list. Which better file there is only an indexer can say, and asking for a whole library would use up
its limit for weeks. So the list says what will be *looked for*, and why, and about how much; not what will be found.

---

# Part 3: Go

Carries out the list, and nothing else. One yes for everything, or for one library or one title to try it first. After it nothing asks again: everyday work has no approvals.

**What the list keeps for it.** When the list is made, it writes down for each title everything that lies in its folders, with size and date, what each becomes, and the single steps on the disk. The Go carries out those steps. It works out none of its own.
The list also keeps what the old apps said and the rules it was made with.

**Order.** First every title is moved and renamed, one after the other. Each leaves *hands off* as soon as its own files have their names. When all are through, what the old apps waited for is asked for, and from then on the search by day and at night goes on by its limits.
A title that has left *hands off* may be looked for while others still move: its own files are in place. When only titles are left that somebody is watching, the others are asked for meanwhile.
(`the_go_does_what_the_list_says`, `a_file_somebody_watches_waits`)

A title that AlphaReign looked after before, and that got files by the import, keeps its folder and its rules. Only what came gets a name (`a_title_of_alphareign_gets_only_the_names_of_what_came`).

A file that just-in-time deletes gets no new name. If nothing of its title stays, the folder keeps its name too. Else it goes along with the folder until it is deleted, and the list says where it is then (`what_is_deleted_later_is_where_the_list_says`). It is not deleted at once: the delay after watching begins when its title is taken over, and the page says so beside the button.

**Files of an old folder that go into another library** go by the same steps, and the title changes its library in the same moment in which the database says that it is moved. The library of an old folder that is empty at the end goes by itself: when none of its titles and files is left, and no title of the Go is open. Its settings are remembered for *Undo*.
Of the folder on the disk only what is empty is removed. With anything in it, the folder stays (`a_folder_with_anything_in_it_stays`). A Go for one library leaves the list as it is for the others (`one_library_goes_and_the_list_holds_for_the_others`).

## What is held back

Before the first step of a title everything in its folders is compared with the list: names, sizes, dates. If anything differs, nothing of the title is done. It stays as it is and left alone, says what is different, and a new list shows it again. The others go on.

| Held back | Test |
|---|---|
| A file that is larger, newer, gone or new since the list, also one beside the video | `what_changed_is_held_back` |
| The rules were changed since: a library, a quality profile, a rule for files, just-in-time. Then the Go stops, and asks for a new list | `changed_rules_stop_the_go` |
| The new name is taken, by a file or folder nobody knew of. Nothing is ever written over | `nothing_is_written_over` |
| Two names that the disk takes for one: capitals, or an accent written in two ways | `names_that_differ_in_letters_or_accents_lose_nothing` |
| Two titles that would get one folder, or a folder in which files of another title lie. The list says so already | `two_titles_never_share_a_folder_by_the_go` |
| A folder without rights, or one that cannot be read, or any other error of the disk. What was done of the title is taken back | `a_folder_without_rights_is_held_back` |
| Somebody is watching it, here or on Plex or Jellyfin: it waits, and is tried again at the end and then every few minutes. There a move would end the viewing, and lose where the person is | `a_file_somebody_watches_waits`, `a_file_somebody_watches_on_plex_or_jellyfin_waits` |

## What lies beside a file

| What | What becomes of it |
|---|---|
| The folder of the title is renamed | Everything in it goes along, also pictures, extras and folders |
| Only the video gets another name or folder | What has the video's name goes with it: `Name.en.srt`, `Name.nfo`, `Name-poster.jpg` |
| Anything else in that folder, such as `season.nfo` or `folder.jpg` | Stays where it is |
| A folder that is empty after that | Is removed. One that was empty before stays |

The list says for each title which goes and which stays (`the_list_says_what_goes_along_and_what_stays`). Files that systems make for themselves (`.DS_Store`, `Thumbs.db`, `@eaDir`) are not compared and not listed.

## Every step, and what happens when the server is killed there

A file is moved by renaming it, in one step that refuses a name that exists. So it is under the old name or under the new one, at every moment. Only on another disk it is copied. The database says what was intended before the disk is touched, and that is on the disk itself first
(`synchronous = FULL`), so that a power cut cannot forget it. At the start of the server, before any job runs, whatever was open is compared with the disk. Each line is one point at which a test breaks off: `every_point_survives_a_kill`.

| # | After this | On the disk | In the database | The next start |
|---|---|---|---|---|
| 1 | Go was pressed | All old | The Go with its titles, all waiting | Begins with the first |
| 2 | The title was compared, its steps are written down | All old | Title *moving*, steps *open*, file at its old path | Does the first step |
| 3 | The folder for the new name was made | All old, and an empty folder | The same | Does the step |
| 4 | The file or folder was renamed | New name | Step *open*, file at its old path | Sees that the old name is gone and the new one is the file that was meant, and writes that down. Before any other job could miss the file |
| 5 | That was written down | New name | Step *done*, file at its new path, in one transaction | Does the next step |
| 6 | All steps are done | New names, perhaps empty folders | Title *moving*, all steps *done* | Compares once more with the list, removes the empty folders |
| 7 | The title is moved | Finished | Title *moved*, left alone | Gives it its rules |
| 8 | It has its rules | Finished | Profile and *kept* are written, still left alone | Once more, which changes nothing |
| 9 | Hands off has ended | Finished | Not left alone, title still *moved* | The same, then marks it *free* |
| 10 | All titles are free | Finished | What was waited for is not asked for yet | Asks for it |
| 11 | A title was asked for | Finished | A request, title still *free* | Sees the request, makes no second one. If what it asks for was not written down yet, that is added (`a_request_that_was_cut_short_is_made_whole`) |
| 12 | The last title is through | Finished | The Go is *going*, all titles *done* | Asks the media servers to look again, and ends it |

With files that go into another library the same points are tried once more, renamed and copied, forwards and back: `every_point_survives_a_kill_on_the_way_to_another_library`. The library is changed with 7, and an emptied one goes after 12.

On another disk step 4 is:

| # | After this | On the disk | In the database | The next start |
|---|---|---|---|---|
| 4a | A part was copied | Old, and a part under a hidden name | Step *open* | Deletes the part, copies again |
| 4b | The copy is whole, was flushed, and is the same byte by byte | Old, and the copy under the hidden name | Step *open* | The same |
| 4c | It has its name | Old and new | Step *copied*, old path. It was written down before the copy got its name, so a file of that name can only be the copy | Compares both byte by byte, and goes on |
| 4d | The database knows the new one | Old and new | Step *named*, new path | Compares both byte by byte, and removes the old one |
| 4e | The old one is removed | New | Step *named* | Step *done* |

Taking back (an error in a title, or *Undo*) goes the same way from the last step to the first, and can be killed at the same points. A title that is being taken back is taken back to the end by the next start, never forwards again.

Killed at random as well, with `kill -9`, and everything compared afterwards: `a_server_that_is_killed_loses_nothing` with some hundred files every time, `a_server_that_is_killed_at_any_moment_loses_nothing` with some thousand by hand. So are
`a_library_goes_and_comes_back_as_it_was` and `thousands_of_files_go_and_come_back_as_they_were` (every byte, date, right and name), and `a_real_other_disk_and_a_full_one` (real small disks, on a Mac only).
For other libraries: `a_library_goes_into_another_one_and_comes_back_as_it_was`, `a_server_that_is_killed_on_the_way_to_another_library_loses_nothing`, and by hand `thousands_of_files_go_into_other_libraries_and_come_back_as_they_were`,
`a_server_that_is_killed_at_any_moment_on_the_way_to_another_library_loses_nothing` and `an_old_folder_on_a_real_other_disk`. By hand:
`cargo test -p ar-takeover --test go_big -- --ignored`.

## Undo

- Of one title, or of all of it, as long as the files are there. The names and folders are the old ones again, byte for byte, with the dates of the files (`undo_gives_every_name_back`). Folders the Go made are removed when nothing is in them.
- The title is left alone again, has the quality profile from before, and what the Go asked for is not asked for any more. So nothing else happens to it, and the next list shows it again.
- **It needs that new list.** The list from before is not pressed for it any more: a file may have been passed over, replaced or fetched since it looked. The page, its button and the server say the same: the title is left out of a Go with the old list, which goes on for the others (`undo_gives_every_name_back`, `one_that_was_undone_waits_for_a_new_list_and_the_others_do_not`).
- A file that was replaced, renamed or deleted since is passed over, and it says so (`undo_passes_over_what_is_not_there`). What was fetched stays. A replaced one is undone with *Put back*.
- If the old name is taken meanwhile, nothing of the title is undone.
- A title that went into another library comes back into that of its old folder. If that library went by itself, it is made again first, with its settings. If its name is taken by then, it gets another one (`a_library_comes_back_when_its_name_or_its_number_is_taken`).
- A title can be undone while others still move. It waits only for the title that is at work (`a_title_can_be_undone_while_the_others_move`).

## Nothing is deleted

| Way a file could go | What prevents it | Test |
|---|---|---|
| The everyday rules delete it once hands off ends | The title is set to *kept* before, unless just-in-time was chosen in the list, which said the number | `nothing_goes_after_the_go_unless_it_was_chosen` |
| Its library converts files, which today replaces the original | The original of a file of the takeover goes to `.alphareign-replaced`, and can be put back. So converting a library needs up to twice its room until *Done* and 30 days more. The original and the new file change places by the steps below. A conversion never writes over a name that exists, and leaves a file alone whose takeover was undone meanwhile | `a_converted_file_of_the_takeover_keeps_its_original` |
| A better file replaces it | As every night: it was checked, and the old one goes to `.alphareign-replaced` | `an_upgrade_passes_the_checks_of_the_night` |
| The replaced ones are deleted after 30 days, before anybody looked | Those of a library of the takeover stay until *Done* and 30 days more. A full disk does not delete them earlier either, as it does elsewhere | `kept_files_of_the_takeover_outlive_it`, `converting_what_was_taken_over_stops_before_the_disk_is_full` |
| Converting fills the disk, as every original is kept | It begins a file only when there is room for it beside its original and `storage.min_free_gb` stays free, with what the downloads on their way still fetch and unpack. It looks again every second, and stops before. The night and a copy of the Go leave it the room it still needs. What waits is said on the page *Done* and under *Health*. It goes on by itself when there is room | `converting_what_was_taken_over_stops_before_the_disk_is_full` |
| The nights after the Go fetch better files for a whole library at once | What was handed over goes behind all other files of the night until *Done* ([nightly-search.md](nightly-search.md)), and a night takes a tenth of the free room at most | `what_a_go_has_handed_over_takes_no_place_of_the_night_from_others` |
| The look for files that are gone meets a file between two names | Both take the same lock for a step | `the_look_for_gone_files_waits_for_a_step` |
| A torrent still seeds it | A rename does not touch the other name of a hard link. A copy to another disk leaves it, and takes room, which is asked for first | `hard_links_stay_linked` |

**A converted file takes the place of its original**, also without a takeover. First it is written down what is meant (`file_switch`). Then the original gets a second name among the kept files; where the disk knows no second names it is moved there. Then the new file gets its name, the old one goes if its name is another, and the database follows in one transaction.
If a step fails, the original is back in its place at once (`an_original_is_back_at_once_when_its_switch_fails`). If the server is killed, its next start looks where the files are: with the new file in place it goes to the end, else back (`a_start_settles_a_switch_that_was_killed`). A disk that is not there is waited for (`a_switch_waits_for_a_disk_that_is_not_there`). Names that differ only in their letters may be one file (`a_name_that_differs_only_in_its_letters_is_one_file`). A better file that an import brings takes the same steps when it has the name of the old one, and always goes back after a kill, as the import is done again. A kept file is never written over by another one ([nightly-search.md](nightly-search.md)).

## The old apps

There is no Go for a title that Sonarr or Radarr still looks after: both would change the same files. The app is asked when Go is pressed, and again each time it goes on.

- It answers, and the titles are not monitored: fine.
- It answers, and some are: no Go for these folders, and the page says how to unmonitor them without deleting a file (`no_go_while_the_old_app_is_at_work`).
- It does not answer: it may be off, or the network is down. AlphaReign cannot tell, so the person says that it is off. A Go that is under way waits for it, and names it (`a_go_says_which_app_it_waits_for`).

What the app looked out for would be lost that way, so AlphaReign remembers it from the first list on. A later list still has it (`what_was_monitored_is_remembered`). Nothing is ever written to the apps.

## Plex and Jellyfin

They may stay for good. Files that stay in their library folder are found again by a server that reads that folder. **For files that go into another library, the server must read the folder of that one too**: add it there before the Go. Both are asked to look again (`the_media_servers_look_at_both_libraries`). The page says for each server and library which folder it must have, before the Go. After the moves each is asked to look again, once for a library.
Watch marks in AlphaReign stay: one is not taken back because the item is gone for a while (`marks_stay_while_plex_finds_the_files_again`), nor because the server has the file again and says that it was not played, when the mark is older than the move (`a_mark_is_not_taken_back_by_a_server_that_forgot_it_over_a_move`). So a mark from before the move can only be taken off in AlphaReign.
Jellyfin 12 takes its own marks along to a new name. After an *Undo* it may say "not played" for a file it knew under that name before, until it is started again. Its database has the mark all the same.

## Going on, pause and stop

It runs in the background and says at which title it is. *Pause* and *Stop* let the title it is at be finished. After a pause or a restart it goes on with the next one. After *Stop* the rest waits, and can be begun later with the same list. One Go at a time; no list is made and no import runs meanwhile
(`pause_stop_and_going_on`, `one_go_at_a_time`). Two jobs never work at it together (`two_jobs_at_once_are_one`).
A press on Go or on going on may carry an id. The same id again gets the first answer and begins nothing, also after a restart (`the_same_press_twice_is_one_go`); that holds for a refusal too (`a_press_that_was_refused_stays_refused`).

It pauses by itself, and says why, when the folder of a library is not there or a disk has no room for a copy (`a_full_disk_pauses_the_go`).

What was there before the import, other libraries, requests and files found by *Find files* are not touched (`what_was_there_before_is_not_touched`).

## Where it stops

- A folder is renamed as a whole. Where the system says that this crosses a disk, as with disks that are merged into one, the title is held back. Nothing is lost, and it keeps its names.
- Rights and dates go along to another disk. Access lists and extra attributes of a system do not.
- A network disk may not know a rename that refuses a name that exists. There AlphaReign looks first and renames then. In the moment between, another program could make a file of that name.
- A folder in which only files of a system are left (`.DS_Store`, `@eaDir`) stays. The dates of folders change.
- Files that came in count in the room that is set for the libraries, as all others.

## What it is not trusted with yet

It was tried with invented libraries on local disks, with kills at every step, and on a Mac with the real Sonarr, Radarr and Jellyfin. That does not prove these:

- **A whole library in one Go.** Try one title first, look at it in the player, undo it if you like, then one library, then the rest. The page says so before the first Go. A real library has names and folders that nobody thought of.
- **Network disks** (SMB, NFS). They may know no second names, no rename that refuses a name that exists, and dates only to two seconds. Each of these is handled, but was tried only by refusing it in a test. What such a disk does when its connection breaks in the middle of a step was not tried.
- **Joined disks** (mergerfs, Unraid, pools). A rename may cross a disk, and free room is a sum of several disks. Such a title is held back or copied, and no such system was tried.
- **Access lists and extra attributes.** They stay with a rename, and are lost where a file is copied to another disk or converted. Who relies on them should look at the first title before going on.
- **Plex.** It was tried only with an invented one.
- **Two mounts of one disk in a container.** That a rename between them is refused, and everything is copied then, was tried with another disk only.

---

# One mount above both folders

Often AlphaReign has a media folder of its own beside the folder of the old apps, and sees only its own:

```
/disk/share/alphareign    mounted as /media: movies, tv, downloads
/disk/share/media         not mounted: movies, tvshows
```

The import needs to see both. Mounted each for itself, every file would be copied. So mount the folder above both, `/disk/share`, as `/media`. The libraries are then in `alphareign/movies` instead of `movies`. **AlphaReign finds that out at its next start**, before anything else looks at a file, and changes what it knows. No file is moved, and nothing has to be typed.

**The steps**

1. Look that no download is on its way, or let it be: what is there goes on afterwards. Make a backup, and stop AlphaReign.
2. Change the mount: the folder above both, at the same place in the container as before. In a compose file `/disk/share/alphareign:/media` becomes `/disk/share:/media`. `AR_MEDIA_DIR` stays as it is. The user of the container needs to write in the old folders too, for the Go.
3. Start. The log says *the media folder is another one, and the libraries were found in it*, and *Libraries* shows the folders `alphareign/movies` and so on.
4. If the log says *Nothing was changed*, stop and mount it as before. Everything is as it was.
5. Then *Settings, Import*: preview, import, list. The list says *renamed* for the old folders.

Without a container it is the same: give the folder above both as the media folder, and start again.

| Rule | Test |
|---|---|
| It looks only when none of the files it knows is where it was. So an everyday start changes nothing | `the_libraries_are_found_one_folder_lower_and_the_files_stay` |
| Exactly one folder in the media folder must have all libraries and their files, by name and size. Of a hundred files five may be missing. Else nothing is written, and the log says why | `nothing_is_written_down_when_the_files_are_not_found` |
| It is written down all at once: the folders of the libraries, of an import, of downloads and of those libraries that went by themselves. Names, rules, marks, requests and dates stay | `the_libraries_are_found_one_folder_lower_and_the_files_stay` |
| Downloads stay where they were too, `alphareign/downloads`, so that a finished one is still renamed into its library. Torrents go on there | `files_of_downloads_are_found_in_their_new_place` |
| No folder is made beside the old ones. A new library without a folder of its own choice goes into `alphareign/` | `the_media_folder_can_be_mounted_one_folder_higher` |
| Mounted as before, it finds the way back in the same manner. Not when files of a library outside of `alphareign/` are known by then: take that library away first, or undo | `the_libraries_are_found_one_folder_lower_and_the_files_stay` |
| A house with 1200 titles without files, and the old folders beside its own, moves over as a whole | `a_house_with_old_folders_beside_its_own_moves_over` |

It is found one folder higher or lower, not two. Plex and Jellyfin have mounts of their own, and notice nothing of this.

---

# Part 4: done

Said when it is true, once, in the app and by the notifications that exist. The page keeps the report: what was planned beside what was done.

| Rule | Test |
|---|---|
| *Done* is said only when nothing is left alone any more except what was chosen to stay so, no title is held back, no Go is open, the marks of every linked person came in, and every file of the old apps is known | `done_is_said_only_when_it_is_true` |
| Else it says *almost done*, with what is left and what to do about it. An import that was only previewed, or stopped, is among it | `almost_done_says_what_is_left` |
| Files that could not be matched count as left, until somebody says that they may stay as they are. So do people without an account here, and apps that were never imported from. It is remembered for each of them | `unmatched_files_are_named_before_done` |
| Files that stay left alone because just-in-time was not chosen do not hold it up | `files_that_were_left_alone_on_purpose_do_not_hold_it_up` |
| Files that just-in-time still deletes do not hold it up either, as nobody has to do anything for that. But it says how many there are, and when they go | `done_says_what_goes_later` |
| For Sonarr, Radarr and Shoko each: not needed any more, or what only it still does | `each_old_app_gets_its_own_answer` |
| An app is still needed while it has files that AlphaReign does not find in the media folder, or titles that could not come in, and it says how many. When somebody said that they may stay as they are it is not needed, and the sentence, as well as the message at the end, still says how many | `an_app_with_files_alphareign_does_not_see_is_still_needed` |
| For files that are not in the media folder the first advice is what is most likely the cause: the folder the app keeps them in, by its name, is not in the media folder yet (see *One mount above both folders*). Each kind of what is left may stay for itself, so a word about one file does not wave through hundreds of others | `the_folder_that_is_missing_is_named_and_each_kind_may_stay_for_itself` |
| Plex and Jellyfin may stay for good. Nothing tells people to remove them | `plex_may_stay` |
| AlphaReign removes nothing. It says how to switch the app off so that it does not delete the files | `done_removes_nothing` |
| The report stays readable: what was planned beside what was done | `the_report_stays` |
| It is told once. After another import that is taken over, once more | `done_is_told_once` |

What is fetched or looked for in better quality is everyday work once it is asked for. It can take months, and some is never found. So *Done* does not wait for it, and the report says how much of it is there by now.
