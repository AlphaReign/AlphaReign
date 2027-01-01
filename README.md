<p align="center">
  <img src="assets/app-icon.svg" width="128" height="128" alt="The AlphaReign icon: a white AR mark on a dark square">
</p>

<h1 align="center">AlphaReign</h1>

<p align="center">
  <strong>Your whole media stack, in one app.</strong><br>
  One program. Two folders. No other services to run beside it.
</p>

<p align="center">
  <a href="https://github.com/AlphaReign/AlphaReign/actions/workflows/ci.yml"><img src="https://github.com/AlphaReign/AlphaReign/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <img src="https://img.shields.io/badge/Docker%20%C2%B7%20Linux%20%C2%B7%20macOS%20%C2%B7%20Windows-18181b" alt="Docker, Linux, macOS and Windows">
  <img src="https://img.shields.io/badge/built%20with-Rust-18181b" alt="Built with Rust">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-GPL--3.0--or--later-18181b" alt="GPL-3.0-or-later licence"></a>
</p>

<p align="center">
  <a href="#running-in-five-minutes">Quick start</a> ·
  <a href="#what-it-does">What it does</a> ·
  <a href="#keep-the-catalogue-hold-only-what-is-next">Just-in-time</a> ·
  <a href="#made-to-be-run-at-home">Self-hosting</a> ·
  <a href="https://alphareign.com/docs/">Documentation</a> ·
  <a href="https://alphareign.com/">alphareign.com</a>
</p>

<p align="center">
  <a href="https://alphareign.com/"><img src="assets/screenshot-home.webp" width="900" alt="The Home page of AlphaReign: posters of titles that are ready to watch and titles that are arriving"></a>
</p>

---

AlphaReign finds, downloads, looks after and plays movies, series, anime and music. It replaces eight apps, includes a built-in video player and streaming engine, and can keep a full catalogue while holding only the files someone is about to watch.

| It replaces | For |
| --- | --- |
| Sonarr | Series |
| Radarr | Movies |
| Lidarr | Music |
| Prowlarr | Indexers |
| Bazarr | Subtitles |
| Seerr | Requests |
| Shoko | Anime |
| SABnzbd | Usenet |

A torrent client and a streaming engine (direct play, on-the-fly remuxing and hardware-accelerated transcoding) are inside it too.

> **Where it stands:** version 0.2. Built-in watching in the browser and the session API for native apps are in place alongside Usenet, torrents, anime, subtitles, music and optional Plex or Jellyfin sync. See [where it stands](https://alphareign.com/docs/#where-it-stands).

## Running in five minutes

```sh
mkdir -p ~/alphareign/data ~/alphareign/media

docker run -d --name alphareign \
  --user "$(id -u):$(id -g)" \
  -p 8282:8282 -p 6881:6881 -p 6881:6881/udp \
  -v ~/alphareign/data:/data \
  -v ~/alphareign/media:/media \
  ghcr.io/alphareign/alphareign:latest
```

1. **Start it.** With Docker as above, or put the program in a folder and run it. Everything it keeps stays in that folder.
2. **Follow the first-run guide.** Open http://localhost:8282, make the admin account, choose a media folder, add an indexer and a Usenet server (or torrent site), and optionally connect Plex or Jellyfin.
3. **Request something.** Search in Discover and press Request. Activity shows the search, the download and the import as they happen.

Port 6881 is only needed for torrents. When another program has 6881 on the host, publish another outside port, such as `-p 6882:6881 -p 6882:6881/udp`, and add `-e AR_TORRENTS_ANNOUNCE_PORT=6882` so that peers are told the port that reaches AlphaReign. `:latest` is the newest release, and each release has its own tag, such as `:v0.1.0`. `:edge` is the newest state of `main`.

More ways to run it, with Docker Compose, as a downloaded program, as a service, behind a reverse proxy, and how to update: [Installation](https://alphareign.com/docs/installation/). The steps of the guide one by one: [Quick start](https://alphareign.com/docs/quick-start/). Coming from Sonarr, Radarr or Shoko: [Bring in what you have](https://alphareign.com/docs/import/).

## What it does

From "I want to watch that" to the file being there, every step is in the same app, so every step knows what the others did.

| | |
| --- | --- |
| **[Find and request](https://alphareign.com/docs/requesting/)** | Search or browse movies, series and anime from TMDB and music from MusicBrainz. Request a title, or add it first to change its settings. |
| **[Downloads inside the app](https://alphareign.com/docs/usenet/)** | A Usenet downloader with repair and unpacking, and a torrent client that seeds. No other download program to install, pair and keep in step. |
| **[The release you want](https://alphareign.com/docs/quality/)** | Four quality levels to start with. Preferred groups, words and languages in order, things a release must have, and one group for a whole season. |
| **[Indexers built in](https://alphareign.com/docs/indexers/)** | Newznab and Torznab indexers, nyaa.si, and the torrent sites that Jackett definitions describe. Usenet goes first, torrents are the fall-back. |
| **[Watch in AlphaReign](https://alphareign.com/docs/watching/)** | Watch right in the browser or from native apps: direct play, fMP4 HLS remuxing, hardware-accelerated transcoding, HDR tone mapping, and styled ASS and PGS subtitles. |
| **[Plex and Jellyfin](https://alphareign.com/docs/media-servers/)** | Optional: AlphaReign tells your media servers to rescan when a file arrives or goes, reads what was watched, and lets people sign in with the account they have. |
| **[Anime done properly](https://alphareign.com/docs/anime/)** | Numbers counted from the first episode, batches, other names, seasons as releases count them, and AniDB to identify files by their content. |
| **[After the download](https://alphareign.com/docs/files/)** | Naming and folders, subtitles from OpenSubtitles, tags for music, and conversion with ffmpeg where a library asks for it. |
| **[A household, not one user](https://alphareign.com/docs/users/)** | Accounts for the people you live with. Each has their own requests, watched marks and messages. Requests can wait for an admin. |
| **[Look after it](https://alphareign.com/docs/activity/)** | Live activity, a list of what is missing, a calendar, health checks, weekly backups of the database, and notifications to your phone. |

## Keep the catalogue. Hold only what is next.

A disk full of things that were watched once is a disk you pay for twice. With just-in-time on, a library holds the next few episodes for each person and lets the rest go.

1. **Someone requests a series.** The whole series joins the catalogue: every season, every episode, with posters and dates.
2. **The next episodes arrive.** AlphaReign downloads the next three episodes that person has not seen. Not the whole series: only what is about to be watched.
3. **They watch.** Right in AlphaReign, or in Plex or Jellyfin. AlphaReign records what was played and fetches the episode after, so three are always ready.
4. **The file goes, the title stays.** A day after it was watched, the file is removed. The catalogue, the history and the watched mark stay. Request it again and it comes back.

- **Off by default.** Without it, AlphaReign keeps every file, like a classic setup.
- **A choice for each library, and for one title:** keep a loved series in full.
- **A file someone still waits to watch is never removed** to make room.
- **Or work a season at a time:** keep it until all of it is watched.

More: [How just-in-time works](https://alphareign.com/docs/just-in-time/).

## Made to be run at home

Small enough for the box in the cupboard, and plain enough to back up with a file copy.

| | |
| --- | --- |
| **One program** | A single file with the web page inside it. Put it in a folder and start it. Or run the Docker image. |
| **Two folders** | `data/` holds the database, backups and logs. `media/` holds the libraries and the downloads. Nothing else is kept. |
| **Closed to others** | The database holds passwords and keys. On Linux and macOS only the account AlphaReign runs as can read it, its copies and backups, the notes on torrents and the logs. On Windows, and on a share that keeps no rights, whoever may open the data folder can read them: let only that account in. |
| **No other services** | SQLite inside. No database server, no message queue, no cache to run beside it. |
| **Set up as code** | Every setting is also an `AR_` environment variable, with `_FILE` for secrets. A YAML file can list libraries, indexers and servers. |
| **Safe to update** | Before a new version changes the database it keeps a copy of the old one. A weekly backup runs by itself. |
| **Free and open** | GPL-3.0-or-later. Written in Rust, with a React front end. Read it, change it, send a fix. |

```
~/alphareign/
  alphareign        the program
  alphareign.yaml   start-up values, if you make one
  data/             the database, settings, backups, logs and cache
  media/            one folder for each library, and downloads/
```

Reference: [Start-up and config file](https://alphareign.com/docs/configuration/) · [Environment variables](https://alphareign.com/docs/environment/) · [Folders and file names](https://alphareign.com/docs/files/) · [Storage and backups](https://alphareign.com/docs/storage/). [alphareign.example.yaml](alphareign.example.yaml) and [docker-compose.example.yml](docker-compose.example.yml) are files to start from, and `alphareign --env-help` prints every variable of the version you run.

## Try it beside what you run now

AlphaReign only reads from Sonarr, Radarr and Shoko. It never changes anything in them, so you can bring your titles in and compare. Titles come in as requested, as watched, or only added to the catalogue: [Bring in what you have](https://alphareign.com/docs/import/).

## Documentation

Everything is at **[alphareign.com/docs](https://alphareign.com/docs/)**:

- **Get started:** [Installation](https://alphareign.com/docs/installation/) · [Quick start](https://alphareign.com/docs/quick-start/) · [How it works](https://alphareign.com/docs/how-it-works/)
- **Use it:** [Watch in AlphaReign](https://alphareign.com/docs/watching/) · [Find and request](https://alphareign.com/docs/requesting/) · [Library and titles](https://alphareign.com/docs/library/) · [Activity and calendar](https://alphareign.com/docs/activity/) · [Your own settings](https://alphareign.com/docs/account/)
- **Set it up:** [Libraries](https://alphareign.com/docs/libraries/) · [Just-in-time](https://alphareign.com/docs/just-in-time/) · [Quality and releases](https://alphareign.com/docs/quality/) · [Indexers](https://alphareign.com/docs/indexers/) · [Usenet](https://alphareign.com/docs/usenet/) · [Torrents](https://alphareign.com/docs/torrents/) · [Plex and Jellyfin](https://alphareign.com/docs/media-servers/) · [Users and sign-in](https://alphareign.com/docs/users/) · [Notifications](https://alphareign.com/docs/notifications/) · [Subtitles](https://alphareign.com/docs/subtitles/) · [Anime](https://alphareign.com/docs/anime/) · [Music](https://alphareign.com/docs/music/)
- **Reference:** [API](https://alphareign.com/docs/api/) · [Troubleshooting](https://alphareign.com/docs/troubleshooting/)

## Build from source

You need Rust (stable) and Node.js 26.

```sh
git clone https://github.com/AlphaReign/AlphaReign.git
cd AlphaReign
make install
```

This builds the front end and the release binary, copies the binary to `~/alphareign/` and starts it there. `make install INSTALL_DIR=/another/folder` uses another folder.

| Command | What it does |
| --- | --- |
| `make build` | Builds the front end, then a debug binary with it inside |
| `make dev-server` | Runs the back end with `data/` and `media/` in this folder |
| `make dev-web` | Runs the front end at http://localhost:5173, with the back end behind it |
| `make test` | Runs the tests and the front end's type check |
| `make lint` | Runs the format check and the linters |

The code is a Rust workspace (tokio, axum, SQLite), with the front end in `web/` (React, Vite, TypeScript, Tailwind CSS, shadcn/ui) compiled into the binary.

| Path | What it is |
| --- | --- |
| `crates/alphareign` | The binary: start-up values, logging, jobs, wiring |
| `crates/ar-server` | HTTP API under `/api/v1`, sign-in, live updates, the front end |
| `crates/ar-db` | SQLite, migrations, typed settings |
| `crates/ar-jobs` | Background job queue and scheduler |
| `crates/ar-catalog` | Libraries, titles, episodes; TMDB and MusicBrainz |
| `crates/ar-lifecycle` | Requests, item states, keep-ahead, watch-then-delete |
| `crates/ar-parser` | Release name parsing |
| `crates/ar-indexers` | Newznab, Torznab and nyaa.si; search and release choice |
| `crates/ar-cardigann` | Torrent sites described by Jackett definitions |
| `crates/ar-usenet` | NZB, NNTP, yEnc, repair and unpack |
| `crates/ar-torrent` | Torrent downloads and seeding |
| `crates/ar-rules` | Rules for files that are not wanted: mark, convert, or look for another release |
| `crates/ar-import` | Naming and moving finished downloads; finding files in a library folder |
| `crates/ar-stream` | Built-in streaming: capability detection, container keyframe readers, fMP4 HLS remuxing, hardware transcoding, shared segment cache |
| `crates/ar-mediaservers` | Plex and Jellyfin: rescans, watch state, play links |
| `crates/ar-subtitles` | Subtitles from OpenSubtitles |
| `crates/ar-anidb` | AniDB: file identification, names, episodes, MyList |
| `crates/ar-sources` | Import from Sonarr, Radarr and Shoko |
| `web/` | The front end |

To try it without real accounts, `cargo run -p ar-usenet --example fake_stack -- 18300 80` starts a stand-in indexer and news server and prints the addresses to enter in Settings. Metadata still comes from TMDB, so a TMDB API key is needed.

## Licence

GPL-3.0-or-later. See [LICENSE](LICENSE).

AlphaReign uses the TMDB API but is not endorsed or certified by TMDB. Anime data comes from AniDB, and music data from MusicBrainz.

The Docker image includes 7-Zip with its RAR decoder (`7zip-rar` from Debian non-free; non-free only because its licence forbids building a RAR compressor with it). Outside Docker, AlphaReign unpacks with the 7-Zip or unrar it finds: the official 7-Zip builds read RAR; on Debian or Ubuntu install `7zip-rar` or `unrar`.
