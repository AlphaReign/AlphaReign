# Plan for 0.2.0-pre.15: sort and filter the library

**Parts 1, 2 and 4 are built** in 0.2.0-pre.15, and of part 3 several genres, ranges of years and the rating (the contract: `api.md`; the times:
`measurements.md`). Part 5, and resolution, HDR and language as filters, are not. How it was before: `GET /api/v1/play/library` sorts by name, date added, year, rating and last played, filters by
genre, person, year and watched, and gives pages of 60; genres, ratings and people are fetched and stored. The Apple app uses it. What is
missing is the web page, a jump to a letter, a better search, and speed in a large library.

## Measured

On the development Mac with an invented library of 3,700 titles and 31,000 files, the median of 5 requests:

| Request | Time |
| --- | --- |
| First page by name, by date added, page 50 | 175, 130, 144 ms |
| By person | 181 ms |
| By a word in the name | 28 ms |
| The list of filters | 17 ms |
| All titles, as the web page loads them today | 62 ms, 552 KB |

A Celeron J4125 is about 7 times slower: more than a second for each page. The reason: for one page of 60 the server counts files,
episodes and watched marks of every title, twice (once for the total).

## Parts, in this order

1. **Speed.** First the filters and the order, on the titles alone; then the counts for the 60 titles of the page. Only "watched" and "last
   played" need all of them, and those come from the few titles the person has touched. The date added is kept with the title. Goal: under
   30 ms here for every line above, which is about 0.2 s on the NAS. No change for the apps.
2. **Letters.** `GET /play/library/filters` also gets `"letters": [{"letter": "A", "at": 0, "count": 41}, ...]` for the list by name;
   `at` is a `cursor`. "The" and "A" are left out as in the order; digits and signs are `#`. Beside them `decades` with counts.
3. **More to filter by:** several genres (`genre=a&genre=b`: both), years as `2010-2019`, `resolution` (2160, 1080, 720), `hdr`, and
   `language` of the sound. All of it is read from the files already.
4. **Web page.** One row above the posters: sort, genre, year, watched, more; what is chosen stands as chips with a cross, and is kept in the
   address, so Back and a link work, and per library for the person. Letters on the right (a computer) or behind a button (a phone). Posters
   load as one scrolls. Choosing several titles and the admin's "missing" filter stay as they are.
5. **Search** with SQLite's own full-text index, no other program: names in every language kept, people, and names of episodes, at the
   beginning of words and without accents. Hits in the title come first. The person who plays a part leads to the list of their films. The
   search in the head of the page shows what is here first, then what can be requested.

1, 2 and 4 make the release; 3 and 5 may follow.

## What a small NAS pays

- Part 1 gives back processor time. The index of part 5 is about 10 MB for the library above and is made once after the update, in some
  seconds, in small steps, so that no other write waits; later it changes with the title.
- Nothing is asked from outside that is not asked today.
- Memory: nothing that stays. The web page loads about 17 KB a page and not all titles at once.

## For the owner to decide

- The library page for people who only watch and the admin's page with states and bulk changes: decided: one page with a switch.
- Is the choice of sort and filter remembered? Decided: for each library and person.
