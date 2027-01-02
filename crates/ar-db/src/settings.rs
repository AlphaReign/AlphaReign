//! Typed settings stored as rows in the `setting` table.
//!
//! Every setting is declared once with a key, a kind, a default and limits.
//! Unknown keys and values of the wrong kind are refused. Reads come from an
//! in-memory cache that is filled at start-up and updated on every write.

use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use serde::Serialize;
use serde_json::{Value, json};

use crate::{Db, DbError, DbResult, now};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SettingKind {
    Bool,
    Int,
    Text,
    /// Text that must never be sent to a browser in full (API keys, tokens).
    Secret,
}

/// Settings most people never change. The app shows them only when "Show advanced" is on.
pub const ADVANCED: &[&str] = &[
    "streaming.ffmpeg_path",
    "streaming.hardware",
    "streaming.cache_dir",
    "streaming.offline_gb",
    "streaming.offline_days",
    "streaming.versions_paused",
    "streaming.sdr_versions",
    "streaming.night_from_hour",
    "streaming.night_to_hour",
    "streaming.read_ahead_seconds",
    "streaming.idle_ahead_seconds",
    "streaming.max_conversions",
    "general.api_key",
    "auth.session_days",
    "network.trusted_proxies",
    "network.local_networks",
    "storage.min_free_gb",
    "torrents.listen_port",
    "torrents.announce_port",
    "torrents.upnp",
    "torrents.max_upload_kbps",
    "torrents.stall_minutes",
    "torrents.seed_hours",
    "indexers.flaresolverr_url",
    "network.proxy_url",
    "indexers.poll_feeds",
    "indexers.searches_at_once",
    "nightly.most_files",
    "nightly.most_calls",
    "usenet.slow_kbps",
    "usenet.slow_from_hour",
    "usenet.slow_to_hour",
    "movies.search_after_days",
    "releases.max_movie_gb",
    "releases.max_episode_gb",
    "anidb.client",
    "anidb.client_version",
    "subtitles.retry_days",
    "subtitles.count_embedded",
    "subtitles.exact_only",
    "subtitles.hearing_impaired",
    "metadata.language",
    "jobs.history_days",
    "backup.keep",
    "music.write_tags",
    "music.album_kinds",
    "music.check_complete",
];

/// Shown in place of a secret that is set.
pub(crate) const HIDDEN: &str = "********";

/// True for a setting that is the address of another program.
fn is_address(key: &str) -> bool {
    FORMATS.iter().any(|(name, format)| *name == key && *format == "address")
}

/// Settings that apply only after AlphaReign is started again.
const RESTART: &[&str] = &[
    "port",
    "network.announce",
    "network.proxy_url",
    "torrents.listen_port",
    "torrents.announce_port",
    "torrents.upnp",
    "torrents.max_download_kbps",
    "torrents.max_upload_kbps",
];

/// How a value is written, where its kind alone does not say it, for an app that draws the field: `hour` (0 to
/// 23), `port`, `path` (on the server's machine), `address`, `list` (with commas between) and `lines` (one on
/// each line).
const FORMATS: &[(&str, &str)] = &[
    ("port", "port"),
    ("torrents.listen_port", "port"),
    ("torrents.announce_port", "port"),
    ("storage.media_dir", "path"),
    ("streaming.cache_dir", "path"),
    ("streaming.ffmpeg_path", "path"),
    ("network.proxy_url", "address"),
    ("indexers.flaresolverr_url", "address"),
    ("network.trusted_proxies", "list"),
    ("network.local_networks", "list"),
    ("releases.languages", "list"),
    ("subtitles.languages", "list"),
    ("music.album_kinds", "list"),
    ("torrents.trackers", "lines"),
    ("usenet.slow_from_hour", "hour"),
    ("usenet.slow_to_hour", "hour"),
    ("nightly.hour", "hour"),
    ("streaming.night_from_hour", "hour"),
    ("streaming.night_to_hour", "hour"),
];

pub type Choices = &'static [(&'static str, &'static str)];

/// The values a setting may have, with a name for each. With the format `list` it may have several of them.
const CHOICES: &[(&str, Choices)] = &[
    (
        "streaming.hardware",
        &[
            ("auto", "Automatic"),
            ("none", "The processor"),
            ("videotoolbox", "VideoToolbox (Mac)"),
            ("qsv", "Quick Sync (Intel)"),
            ("vaapi", "VAAPI (Linux)"),
            ("nvenc", "NVENC (Nvidia)"),
        ],
    ),
    (
        "subtitles.hearing_impaired",
        &[("avoid", "Only when there is no other"), ("prefer", "First"), ("only", "No others")],
    ),
    (
        "music.album_kinds",
        &[
            ("album", "Studio albums"),
            ("ep", "EPs"),
            ("single", "Singles"),
            ("live", "Live"),
            ("compilation", "Compilations"),
            ("soundtrack", "Soundtracks"),
            ("remix", "Remixes"),
            ("demo", "Demos"),
            ("dj-mix", "DJ mixes"),
            ("mixtape/street", "Mixtapes"),
            ("spokenword", "Spoken word"),
            ("interview", "Interviews"),
            ("audiobook", "Audiobooks"),
            ("audio drama", "Audio dramas"),
            ("field recording", "Field recordings"),
            ("broadcast", "Broadcasts"),
            ("other", "Others"),
        ],
    ),
];

fn of<T: Copy>(list: &[(&str, T)], key: &str) -> Option<T> {
    list.iter().find(|(k, _)| *k == key).map(|(_, v)| *v)
}

/// The values this setting may have, with a name for each.
pub fn choices(key: &str) -> Option<Choices> {
    of(CHOICES, key)
}

/// Settings shown together under one name.
#[derive(Debug, Clone, Serialize)]
pub struct Group {
    /// The `group` of its settings.
    pub name: &'static str,
    pub help: Option<&'static str>,
    /// Tries what is saved in this group.
    pub test: Option<Action>,
}

/// Something a button does: a route of the API that takes `{}`.
#[derive(Debug, Clone, Serialize)]
pub struct Action {
    pub label: &'static str,
    pub method: &'static str,
    pub path: &'static str,
}

/// A page of the settings, in the order they are shown. One without groups has only things with routes of their
/// own, such as the accounts an import comes from.
#[derive(Debug, Clone, Serialize)]
pub struct Section {
    pub id: &'static str,
    pub name: &'static str,
    pub groups: Vec<Group>,
}

/// Where every group of settings is shown. An app draws the settings from this and from `list`.
pub fn sections() -> Vec<Section> {
    let group = |name, help| Group { name, help: Some(help), test: None };
    let plain = |name| Group { name, help: None, test: None };
    let tested =
        |name, help, label, path| Group { name, help: Some(help), test: Some(Action { label, method: "POST", path }) };
    let section = |id, name, groups| Section { id, name, groups };
    vec![
        section(
            "general",
            "General",
            vec![
                group("General", "How this AlphaReign shows itself."),
                group("Security", "Sign-in and access."),
                tested(
                    "Metadata",
                    "Where titles, posters and descriptions come from.",
                    "Test the TMDB key",
                    "/tmdb/test",
                ),
                group("System", "Housekeeping."),
            ],
        ),
        section("libraries", "Libraries", vec![group("Music", "For music libraries.")]),
        section("quality", "Quality", vec![plain("Quality")]),
        section(
            "storage",
            "Storage",
            vec![
                group(
                    "Just-in-time",
                    "Keep only what is about to be watched. With the switch off, AlphaReign keeps every file.",
                ),
                group("Storage", "Disk space rules."),
            ],
        ),
        section(
            "downloads",
            "Downloads",
            vec![
                group("Downloads", "For Usenet and torrents alike."),
                group("Torrents", "How AlphaReign downloads and seeds torrents."),
                group("Night search", "What is missing and what could be better is looked for once a night."),
            ],
        ),
        section(
            "subtitles",
            "Subtitles",
            vec![tested(
                "Subtitles",
                "Subtitles from OpenSubtitles.com, with your own key and account.",
                "Test the OpenSubtitles key",
                "/subtitles/test",
            )],
        ),
        section("streaming", "Streaming", vec![plain("Streaming")]),
        section(
            "anime",
            "Anime",
            vec![tested(
                "AniDB",
                "AniDB knows anime files by their content: which anime, episode and release group a file is.",
                "Test the AniDB sign-in",
                "/anidb/test",
            )],
        ),
        section(
            "connections",
            "Connections",
            vec![group("Torrent sites", "For the torrent sites AlphaReign searches with a definition.")],
        ),
        section("import", "Import", vec![]),
        section("users", "Users", vec![group("Requests", "Limits for household users.")]),
    ]
}

#[derive(Debug, Clone, Serialize)]
pub struct SettingDef {
    pub key: &'static str,
    pub kind: SettingKind,
    pub group: &'static str,
    pub label: &'static str,
    pub help: &'static str,
    #[serde(skip)]
    pub default: fn() -> Value,
    pub min: Option<i64>,
    pub max: Option<i64>,
}

/// Settings known to this build. New modules add their rows here.
pub fn definitions() -> &'static [SettingDef] {
    &[
        SettingDef {
            key: "general.instance_name",
            kind: SettingKind::Text,
            group: "General",
            label: "Instance name",
            help: "Shown in the browser title and in notifications.",
            default: || json!("AlphaReign"),
            min: None,
            max: Some(64),
        },
        SettingDef {
            key: "storage.media_dir",
            kind: SettingKind::Text,
            group: "General",
            label: "Top folder for media",
            help: "One folder for everything: a folder for each library, and the downloads. Give its full path, such as /srv/media or D:\\Media. Point Plex and Jellyfin at the library folders in it. Empty keeps everything in the folder media beside the AlphaReign program. Files already in another place are not moved.",
            default: || json!(""),
            min: None,
            max: Some(1024),
        },
        SettingDef {
            key: "port",
            kind: SettingKind::Int,
            group: "General",
            label: "Port",
            help: "The port AlphaReign's page is on. A change applies when AlphaReign is started again; the address then ends with the new number. In Docker, leave this and change the port that is published.",
            default: || json!(8282),
            min: Some(1),
            max: Some(65535),
        },
        SettingDef {
            key: "general.api_key",
            kind: SettingKind::Secret,
            group: "General",
            label: "API key",
            help: "Lets scripts call the API with the X-Api-Key header.",
            default: || json!(""),
            min: None,
            max: None,
        },
        SettingDef {
            key: "auth.session_days",
            kind: SettingKind::Int,
            group: "Security",
            label: "Stay signed in (days)",
            help: "How long a browser stays signed in without activity.",
            default: || json!(30),
            min: Some(1),
            max: Some(365),
        },
        SettingDef {
            key: "auth.media_server_sign_in",
            kind: SettingKind::Bool,
            group: "Security",
            label: "People may sign in with Plex or Jellyfin",
            help: "Anyone who has an account on one of your media servers can sign in to AlphaReign with it and gets a user account. Off: only accounts you make here can sign in.",
            default: || json!(true),
            min: None,
            max: None,
        },
        SettingDef {
            key: "network.trusted_proxies",
            kind: SettingKind::Text,
            group: "Security",
            label: "Trusted reverse proxies",
            help: "IP addresses or CIDR ranges (comma-separated, such as 127.0.0.1, 172.16.0.0/12) of reverse proxies you run in front of AlphaReign. Forwarded client addresses (X-Forwarded-For, X-Real-IP) are trusted from these proxies; empty trusts local and private addresses.",
            default: || json!(""),
            min: None,
            max: Some(500),
        },
        SettingDef {
            key: "network.local_networks",
            kind: SettingKind::Text,
            group: "Security",
            label: "Extra home network ranges",
            help: "Additional IP addresses or CIDR ranges (comma-separated, such as a home IPv6 /64 prefix) that count as inside the home and are not held to the outside streaming bitrate limit.",
            default: || json!(""),
            min: None,
            max: Some(500),
        },
        SettingDef {
            key: "network.announce",
            kind: SettingKind::Bool,
            group: "General",
            label: "Show on the home network",
            help: "AlphaReign's apps find this server by themselves (Bonjour). In Docker this works only with the host's network. Start AlphaReign again after a change.",
            default: || json!(true),
            min: None,
            max: None,
        },
        SettingDef {
            key: "jit.enabled",
            kind: SettingKind::Bool,
            group: "Just-in-time",
            label: "Enable just-in-time",
            help: "Off: every library keeps its files, like a classic setup. On: a library can be set to delete files after they are watched.",
            default: || json!(false),
            min: None,
            max: None,
        },
        SettingDef {
            key: "jit.delete_delay_hours",
            kind: SettingKind::Int,
            group: "Just-in-time",
            label: "Delete delay (hours)",
            help: "How long a watched file stays on disk before it is deleted.",
            default: || json!(24),
            min: Some(0),
            max: Some(720),
        },
        SettingDef {
            key: "jit.keep_ahead",
            kind: SettingKind::Int,
            group: "Just-in-time",
            label: "Keep ahead (episodes)",
            help: "How many unwatched episodes to keep on disk ahead of the requester.",
            default: || json!(3),
            min: Some(1),
            max: Some(50),
        },
        SettingDef {
            key: "requests.active_title_limit",
            kind: SettingKind::Int,
            group: "Requests",
            label: "Active titles per user",
            help: "How many titles a user may have in progress at once in just-in-time libraries.",
            default: || json!(10),
            min: Some(1),
            max: Some(1000),
        },
        SettingDef {
            key: "general.onboarding_done",
            kind: SettingKind::Bool,
            group: "General",
            label: "First-run guide finished",
            help: "Turn this off to go through the first-run guide again.",
            default: || json!(false),
            min: None,
            max: None,
        },
        SettingDef {
            key: "storage.budget_gb",
            kind: SettingKind::Int,
            group: "Storage",
            label: "Most space the libraries may take (GB)",
            help: "0 is no limit. Over the limit, AlphaReign makes room in just-in-time libraries: first files that were watched, then files nobody asks for any more. Files in a keep library and files someone still waits to watch are never touched. Replaced files that are kept for 30 days are not counted.",
            default: || json!(0),
            min: Some(0),
            max: Some(10_000_000),
        },
        SettingDef {
            key: "storage.min_free_gb",
            kind: SettingKind::Int,
            group: "Storage",
            label: "Minimum free space (GB)",
            help: "Below this, AlphaReign frees space or holds new downloads. Files that were replaced and are kept for 30 days go first, the oldest first.",
            default: || json!(20),
            min: Some(0),
            max: Some(100_000),
        },
        SettingDef {
            key: "torrents.seed_ratio_percent",
            kind: SettingKind::Int,
            group: "Torrents",
            label: "Seed until this much is given back (percent)",
            help: "After a torrent is in the library it goes on seeding until it has uploaded this share of its size. 100 gives back as much as was taken.",
            default: || json!(100),
            min: Some(0),
            max: Some(10_000),
        },
        SettingDef {
            key: "torrents.seed_hours",
            kind: SettingKind::Int,
            group: "Torrents",
            label: "Seed for at most (hours)",
            help: "Seeding also stops after this time, whatever was given back. The download copy is then deleted; the file in the library stays. 0 stops seeding at once.",
            default: || json!(72),
            min: Some(0),
            max: Some(8760),
        },
        SettingDef {
            key: "torrents.trackers",
            kind: SettingKind::Text,
            group: "Torrents",
            label: "Trackers added to every torrent",
            help: "Announce addresses, one on each line. AlphaReign adds them to every torrent it downloads, so more peers are found.",
            default: || json!(""),
            min: None,
            max: Some(20_000),
        },
        SettingDef {
            key: "backup.keep",
            kind: SettingKind::Int,
            group: "System",
            label: "Weekly backups to keep",
            help: "Once a week AlphaReign puts a copy of its database (catalogue, history, settings) in the backups folder of its data folder, and keeps this many. Media files are not part of it. 0 makes no backups.",
            default: || json!(4),
            min: Some(0),
            max: Some(52),
        },
        SettingDef {
            key: "requests.need_approval",
            kind: SettingKind::Bool,
            group: "Requests",
            label: "Requests wait for an admin",
            help: "A request by a household user starts only after an admin has allowed it on the Activity page. An admin's own requests start at once.",
            default: || json!(false),
            min: None,
            max: None,
        },
        SettingDef {
            key: "problems.auto_replace",
            kind: SettingKind::Bool,
            group: "Requests",
            label: "Replace a file when a problem is reported",
            help: "When somebody reports a problem with the picture or the sound, the release is blocked and AlphaReign looks for another one at once. The file stays until the new one is here. Off: an admin decides for each report.",
            default: || json!(false),
            min: None,
            max: None,
        },
        SettingDef {
            key: "downloads.paused",
            kind: SettingKind::Bool,
            group: "Downloads",
            label: "Pause all downloads",
            help: "Downloads that are running stop where they are and go on when you turn this off. Nothing new starts while it is on. Searches and imports go on as usual.",
            default: || json!(false),
            min: None,
            max: None,
        },
        SettingDef {
            key: "usenet.max_kbps",
            kind: SettingKind::Int,
            group: "Downloads",
            label: "Fastest Usenet download (KB/s)",
            help: "0 is no limit. The limit for torrents is under Torrents.",
            default: || json!(0),
            min: Some(0),
            max: Some(4_000_000),
        },
        SettingDef {
            key: "usenet.slow_kbps",
            kind: SettingKind::Int,
            group: "Downloads",
            label: "Usenet speed in the slow hours (KB/s)",
            help: "Another limit for part of the day, for when the line is needed for other things. 0 is off.",
            default: || json!(0),
            min: Some(0),
            max: Some(4_000_000),
        },
        SettingDef {
            key: "usenet.slow_from_hour",
            kind: SettingKind::Int,
            group: "Downloads",
            label: "Slow hours start at (hour, 0 to 23)",
            help: "By the clock of the machine AlphaReign runs on.",
            default: || json!(18),
            min: Some(0),
            max: Some(23),
        },
        SettingDef {
            key: "usenet.slow_to_hour",
            kind: SettingKind::Int,
            group: "Downloads",
            label: "Slow hours end at (hour, 0 to 23)",
            help: "An end before the start runs through the night: from 22 to 6.",
            default: || json!(23),
            min: Some(0),
            max: Some(23),
        },
        SettingDef {
            key: "music.album_kinds",
            kind: SettingKind::Text,
            group: "Music",
            label: "Kinds of albums to list",
            help: "With commas between: album, ep, single, live, compilation, soundtrack, remix, demo. An album is listed when every kind it has is named here: \"album, ep\" lists studio albums and EPs, and adding live lists live albums too. Press Refresh on an artist to apply a change.",
            default: || json!("album, ep"),
            min: None,
            max: Some(120),
        },
        SettingDef {
            key: "music.check_complete",
            kind: SettingKind::Bool,
            group: "Music",
            label: "Refuse an album with tracks missing",
            help: "A download with fewer sound files than the shortest edition of the album at MusicBrainz is not taken, and AlphaReign looks for another release. An album in one file with a .cue sheet is taken as it is.",
            default: || json!(true),
            min: None,
            max: None,
        },
        SettingDef {
            key: "music.write_tags",
            kind: SettingKind::Bool,
            group: "Music",
            label: "Write tags in new albums",
            help: "When an album comes in, AlphaReign writes the artist, the album name and the year in its sound files, as MusicBrainz has them. Track titles and numbers are left as they are. Files that were there before are not changed.",
            default: || json!(true),
            min: None,
            max: None,
        },
        SettingDef {
            key: "movies.search_after_days",
            kind: SettingKind::Int,
            group: "Quality",
            label: "Days after a movie comes out before it is searched for",
            help: "A requested movie is not searched for before the day it comes out. Add days here to wait for a good copy: a movie is often in cinemas for some weeks first. 0 starts on the day itself.",
            default: || json!(0),
            min: Some(0),
            max: Some(365),
        },
        SettingDef {
            key: "releases.languages",
            kind: SettingKind::Text,
            group: "Quality",
            label: "Languages of releases",
            help: "Language codes with commas between, such as en, de. A release whose name says it is in another language, such as FRENCH or GERMAN, is taken only when that is the language the title was made in or one of these. Write any to take every language.",
            default: || json!("en"),
            min: None,
            max: Some(200),
        },
        SettingDef {
            key: "releases.max_movie_gb",
            kind: SettingKind::Int,
            group: "Quality",
            label: "Largest movie (GB)",
            help: "A movie release larger than this is not taken. 0 is no limit.",
            default: || json!(0),
            min: Some(0),
            max: Some(1000),
        },
        SettingDef {
            key: "releases.max_episode_gb",
            kind: SettingKind::Int,
            group: "Quality",
            label: "Largest episode (GB)",
            help: "A release of one episode larger than this is not taken. A season pack is not held to it. 0 is no limit.",
            default: || json!(0),
            min: Some(0),
            max: Some(1000),
        },
        SettingDef {
            key: "indexers.searches_at_once",
            kind: SettingKind::Int,
            group: "Torrent sites",
            label: "Searches at once",
            help: "How many wanted items are searched for at the same time. Each indexer still answers one search at a time, with a short pause between two, and keeps to its daily limit. More clears a long queue sooner.",
            default: || json!(2),
            min: Some(1),
            max: Some(6),
        },
        SettingDef {
            key: "nightly.enabled",
            kind: SettingKind::Bool,
            group: "Night search",
            label: "Look for everything once a night",
            help: "Every movie and episode that was asked for and is missing is searched for, and a better file where one does not meet what its library or title prefers. Each indexer is sent only so many calls in a night. What it did is under Activity.",
            default: || json!(true),
            min: None,
            max: None,
        },
        SettingDef {
            key: "nightly.files",
            kind: SettingKind::Bool,
            group: "Night search",
            label: "Also for a better file",
            help: "First of all the dub, where a library prefers or requires dual audio; then a better quality, and the release group of the season. The file that is there stays until the new one was read to its end and is right, and is then kept for 30 days. Nothing is replaced while somebody watches it, or after everybody who asked for it has watched it.",
            default: || json!(true),
            min: None,
            max: None,
        },
        SettingDef {
            key: "nightly.words",
            kind: SettingKind::Bool,
            group: "Night search",
            label: "Also when a file matches nothing preferred",
            help: "A file whose release has nothing of the preferred list of its library or title, or lacks a required word, is replaced by one that has it. A new list can mean a new download for every file of a library. It needs the setting above, and a quality profile that allows upgrades.",
            default: || json!(false),
            min: None,
            max: None,
        },
        SettingDef {
            key: "nightly.most_files",
            kind: SettingKind::Int,
            group: "Night search",
            label: "Better files in one night, at most",
            help: "So that a new wish for a large library does not fetch all of it at once. Instead of single files it can be up to three whole seasons. A night brings fewer when that would take more than a tenth of the free room on the disk, or more time than is left. What is missing does not count.",
            default: || json!(60),
            min: Some(1),
            max: Some(500),
        },
        SettingDef {
            key: "nightly.most_calls",
            kind: SettingKind::Int,
            group: "Night search",
            label: "Calls to one indexer in one night, at most",
            help: "Indexers block accounts that ask too much. What is missing and what lacks the dub goes first; what was not reached goes first the next night. An indexer with a daily limit of its own is sent at most half of that instead.",
            default: || json!(300),
            min: Some(10),
            max: Some(20_000),
        },
        SettingDef {
            key: "nightly.hour",
            kind: SettingKind::Int,
            group: "Night search",
            label: "It starts at (hour, 0 to 23)",
            help: "By the clock of the machine AlphaReign runs on. It takes as long as the indexers need, at most six hours.",
            default: || json!(2),
            min: Some(0),
            max: Some(23),
        },
        SettingDef {
            key: "indexers.poll_feeds",
            kind: SettingKind::Bool,
            group: "Torrent sites",
            label: "Watch the indexers for new releases",
            help: "Every 15 minutes AlphaReign reads the newest releases of each indexer and takes what is wanted. It costs each indexer one call. Off: a wanted title is only searched for by name, at longer and longer waits.",
            default: || json!(true),
            min: None,
            max: None,
        },
        SettingDef {
            key: "network.proxy_url",
            kind: SettingKind::Text,
            group: "Torrent sites",
            label: "Proxy for the web",
            help: "An address such as http://proxy.lan:3128 or socks5://127.0.0.1:1080. AlphaReign then reaches indexers, torrent sites, TMDB and every other website through it. Machines in your own network, such as Plex, are reached directly, and Usenet servers do not use it. Start AlphaReign again after a change.",
            default: || json!(""),
            min: None,
            max: Some(300),
        },
        SettingDef {
            key: "indexers.flaresolverr_url",
            kind: SettingKind::Text,
            group: "Torrent sites",
            label: "FlareSolverr address",
            help: "Some torrent sites put a browser check in front of their pages. FlareSolverr is a separate program that passes the check; when you run one, give its address here, for example http://localhost:8191. Empty means none.",
            default: || json!(""),
            min: None,
            max: Some(300),
        },
        SettingDef {
            key: "torrents.listen_port",
            kind: SettingKind::Int,
            group: "Torrents",
            label: "Port for incoming connections",
            help: "Other peers reach AlphaReign on this port, which makes seeding work well. Open it in your router, or leave that to the next switch. Changes apply after a restart.",
            default: || json!(6881),
            min: Some(1024),
            max: Some(65535),
        },
        SettingDef {
            key: "torrents.announce_port",
            kind: SettingKind::Int,
            group: "Torrents",
            label: "Port other peers are told to use",
            help: "Leave at 0 to tell them the port above. When a container or router sends another outside port to it (for example 6882 outside to 6881 inside, because 6881 is taken), enter the outside port here. Changes apply after a restart.",
            default: || json!(0),
            min: Some(0),
            max: Some(65535),
        },
        SettingDef {
            key: "torrents.upnp",
            kind: SettingKind::Bool,
            group: "Torrents",
            label: "Ask the router to open the port",
            help: "Uses UPnP. Turn it off when you open the port yourself or the router does not allow it. Changes apply after a restart.",
            default: || json!(true),
            min: None,
            max: None,
        },
        SettingDef {
            key: "torrents.max_download_kbps",
            kind: SettingKind::Int,
            group: "Torrents",
            label: "Fastest download (KB/s)",
            help: "0 is no limit. Changes apply after a restart.",
            default: || json!(0),
            min: Some(0),
            max: Some(4_000_000),
        },
        SettingDef {
            key: "torrents.max_upload_kbps",
            kind: SettingKind::Int,
            group: "Torrents",
            label: "Fastest upload (KB/s)",
            help: "0 is no limit. Changes apply after a restart.",
            default: || json!(0),
            min: Some(0),
            max: Some(4_000_000),
        },
        SettingDef {
            key: "torrents.stall_minutes",
            kind: SettingKind::Int,
            group: "Torrents",
            label: "Give up when nothing arrives for (minutes)",
            help: "A torrent that finds no peers, or stops receiving, for this long is dropped and the next release is tried.",
            default: || json!(30),
            min: Some(1),
            max: Some(1440),
        },
        SettingDef {
            key: "anidb.add_titles",
            kind: SettingKind::Bool,
            group: "AniDB",
            label: "Add and update titles from AniDB",
            help: "Anime that only AniDB knows can be added from its search and are kept up to date from it. Needs the account below; it does not hash any file.",
            default: || json!(true),
            min: None,
            max: None,
        },
        SettingDef {
            key: "anidb.enabled",
            kind: SettingKind::Bool,
            group: "AniDB",
            label: "Hash anime files and ask AniDB about them",
            help: "AlphaReign works out a file's ED2K hash and asks AniDB which anime, episode and release group it is. Only files in anime libraries are asked about, one every few seconds.",
            default: || json!(false),
            min: None,
            max: None,
        },
        SettingDef {
            key: "anidb.username",
            kind: SettingKind::Text,
            group: "AniDB",
            label: "AniDB user name",
            help: "Your account at anidb.net.",
            default: || json!(""),
            min: None,
            max: Some(64),
        },
        SettingDef {
            key: "anidb.password",
            kind: SettingKind::Secret,
            group: "AniDB",
            label: "AniDB password",
            help: "Kept in AlphaReign's database and sent only to AniDB.",
            default: || json!(""),
            min: None,
            max: None,
        },
        SettingDef {
            key: "anidb.udp_api_key",
            kind: SettingKind::Secret,
            group: "AniDB",
            label: "UDP API key",
            help: "From your AniDB profile settings. With it the session is encrypted and the password is not sent in the clear.",
            default: || json!(""),
            min: None,
            max: None,
        },
        SettingDef {
            key: "anidb.client",
            kind: SettingKind::Text,
            group: "AniDB",
            label: "Client name",
            help: "The name of the UDP client AlphaReign is known by at AniDB. Change it only when you registered a client of your own at AniDB under Software, Add new project. AniDB refuses a client it does not know.",
            default: || json!("alphareignserver"),
            min: None,
            max: Some(32),
        },
        SettingDef {
            key: "anidb.client_version",
            kind: SettingKind::Int,
            group: "AniDB",
            label: "Client version",
            help: "The version you gave the client at AniDB.",
            default: || json!(1),
            min: Some(1),
            max: Some(100_000),
        },
        SettingDef {
            key: "anidb.mylist",
            kind: SettingKind::Bool,
            group: "AniDB",
            label: "Add files to my AniDB MyList",
            help: "Each anime file AniDB knows is put in your MyList as being on disk.",
            default: || json!(false),
            min: None,
            max: None,
        },
        SettingDef {
            key: "subtitles.enabled",
            kind: SettingKind::Bool,
            group: "Subtitles",
            label: "Look for subtitles",
            help: "After a file arrives AlphaReign looks for subtitles at OpenSubtitles.com and puts them beside the video. Subtitle files that come with a download are always kept.",
            default: || json!(false),
            min: None,
            max: None,
        },
        SettingDef {
            key: "subtitles.languages",
            kind: SettingKind::Text,
            group: "Subtitles",
            label: "Languages",
            help: "Language codes with commas between, such as en, nl. A region is written like pt-br or zh-tw. A language the video already has a subtitle for is not fetched again.",
            default: || json!("en"),
            min: None,
            max: Some(100),
        },
        SettingDef {
            key: "subtitles.count_embedded",
            kind: SettingKind::Bool,
            group: "Subtitles",
            label: "Subtitles inside the video count",
            help: "A subtitle track inside the video file counts as having that language, so no file is fetched for it. Off: a subtitle file is fetched all the same.",
            default: || json!(true),
            min: None,
            max: None,
        },
        SettingDef {
            key: "subtitles.skip_spoken",
            kind: SettingKind::Bool,
            group: "Subtitles",
            label: "No subtitle for the language that is spoken",
            help: "A video whose sound is in one of your languages gets no subtitle file in that language.",
            default: || json!(false),
            min: None,
            max: None,
        },
        SettingDef {
            key: "subtitles.exact_only",
            kind: SettingKind::Bool,
            group: "Subtitles",
            label: "Only subtitles made for the same release",
            help: "A subtitle is taken only when it was made for this very file or for the same release, so it is in step with the picture. Off: when none such is there, the one most people took is used.",
            default: || json!(false),
            min: None,
            max: None,
        },
        SettingDef {
            key: "subtitles.hearing_impaired",
            kind: SettingKind::Text,
            group: "Subtitles",
            label: "Subtitles that also describe sounds",
            help: "Subtitles for people who hear badly describe sounds as well as speech. Write avoid to take them only when there is no other, prefer to take them first, or only to take no others.",
            default: || json!("avoid"),
            min: None,
            max: Some(10),
        },
        SettingDef {
            key: "subtitles.retry_days",
            kind: SettingKind::Int,
            group: "Subtitles",
            label: "Keep looking for (days)",
            help: "Subtitles for a new release are often not there yet. AlphaReign looks again every six hours for this many days, then stops.",
            default: || json!(14),
            min: Some(0),
            max: Some(365),
        },
        SettingDef {
            key: "subtitles.opensubtitles_api_key",
            kind: SettingKind::Secret,
            group: "Subtitles",
            label: "OpenSubtitles API key",
            help: "From opensubtitles.com, your profile, API consumers.",
            default: || json!(""),
            min: None,
            max: None,
        },
        SettingDef {
            key: "subtitles.opensubtitles_username",
            kind: SettingKind::Text,
            group: "Subtitles",
            label: "OpenSubtitles user name",
            help: "With an account more downloads a day are allowed.",
            default: || json!(""),
            min: None,
            max: Some(100),
        },
        SettingDef {
            key: "subtitles.opensubtitles_password",
            kind: SettingKind::Secret,
            group: "Subtitles",
            label: "OpenSubtitles password",
            help: "Kept in AlphaReign's database and sent only to OpenSubtitles.",
            default: || json!(""),
            min: None,
            max: None,
        },
        SettingDef {
            key: "metadata.tmdb_api_key",
            kind: SettingKind::Secret,
            group: "Metadata",
            label: "TMDB API key",
            help: "Your key from themoviedb.org (the v3 key or the v4 read access token). Needed to search and add movies.",
            default: || json!(""),
            min: None,
            max: Some(600),
        },
        SettingDef {
            key: "metadata.language",
            kind: SettingKind::Text,
            group: "Metadata",
            label: "Metadata language",
            help: "Language for titles and overviews, as a code such as en-US.",
            default: || json!("en-US"),
            min: None,
            max: Some(10),
        },
        SettingDef {
            key: "metadata.region",
            kind: SettingKind::Text,
            group: "Metadata",
            label: "Country",
            help: "Your country as a two-letter code such as US or NL. It decides which streaming services a title page lists.",
            default: || json!("US"),
            min: None,
            max: Some(2),
        },
        SettingDef {
            key: "jobs.history_days",
            kind: SettingKind::Int,
            group: "System",
            label: "Keep finished jobs (days)",
            help: "Finished and failed background jobs older than this are removed.",
            default: || json!(7),
            min: Some(1),
            max: Some(365),
        },
        SettingDef {
            key: "streaming.enabled",
            kind: SettingKind::Bool,
            group: "Streaming",
            label: "Watch in AlphaReign",
            help: "People can play titles in this app: the file as it is when the device can play it, otherwise repackaged or converted on the fly with ffmpeg.",
            default: || json!(false),
            min: None,
            max: None,
        },
        SettingDef {
            key: "streaming.ffmpeg_path",
            kind: SettingKind::Text,
            group: "Streaming",
            label: "ffmpeg",
            help: "The folder that holds ffmpeg and ffprobe, or the full path of ffmpeg. Empty: ffmpeg beside the AlphaReign program, else the one the system finds. The Health page says what it can do.",
            default: || json!(""),
            min: None,
            max: Some(1024),
        },
        SettingDef {
            key: "streaming.hardware",
            kind: SettingKind::Text,
            group: "Streaming",
            label: "Hardware for converting video",
            help: "auto: the first that passes a test at start (VideoToolbox, Quick Sync, VAAPI, NVENC), else the processor. none: always the processor. Or name one: videotoolbox, qsv, vaapi, nvenc.",
            default: || json!("auto"),
            min: None,
            max: Some(32),
        },
        SettingDef {
            key: "streaming.cache_dir",
            kind: SettingKind::Text,
            group: "Streaming",
            label: "Folder for stream pieces",
            help: "Where pieces of streams are kept while people watch. Empty: cache/stream in the data folder. A fast disk helps.",
            default: || json!(""),
            min: None,
            max: Some(1024),
        },
        SettingDef {
            key: "streaming.cache_gb",
            kind: SettingKind::Int,
            group: "Streaming",
            label: "Most space for stream pieces (GB)",
            help: "The oldest pieces go first when this is reached.",
            default: || json!(10),
            min: Some(1),
            max: Some(10_000),
        },
        SettingDef {
            key: "streaming.offline_gb",
            kind: SettingKind::Int,
            group: "Streaming",
            label: "Most space for downloads prepared for devices (GB)",
            help: "Movies converted for a phone or tablet wait here until it has fetched them. When this is reached, or the minimum free space of the disk, the next ones wait. A single larger movie is still prepared when nothing else is there.",
            default: || json!(30),
            min: Some(1),
            max: Some(100_000),
        },
        SettingDef {
            key: "streaming.offline_days",
            kind: SettingKind::Int,
            group: "Streaming",
            label: "Keep downloads prepared for devices (days)",
            help: "A prepared file nobody fetched for this long is removed. It is prepared again when the device asks for it.",
            default: || json!(7),
            min: Some(1),
            max: Some(365),
        },
        SettingDef {
            key: "streaming.versions_paused",
            kind: SettingKind::Bool,
            group: "Streaming",
            label: "Make no versions for now",
            help: "Holds the making of the versions that conversion profiles ask for. Those that are made can still be watched.",
            default: || json!(false),
            min: None,
            max: None,
        },
        SettingDef {
            key: "streaming.read_ahead_seconds",
            kind: SettingKind::Int,
            group: "Streaming",
            label: "Prepare ahead of the viewer (seconds)",
            help: "How far ahead of what someone watches AlphaReign prepares the stream before it waits. More is smoother on a shaky network and uses more disk.",
            default: || json!(120),
            min: Some(20),
            max: Some(1800),
        },
        SettingDef {
            key: "streaming.idle_ahead_seconds",
            kind: SettingKind::Int,
            group: "Streaming",
            label: "Convert ahead while the computer is idle (seconds)",
            help: "While there is room to spare, a converted stream is prepared this far ahead of the viewer, so a jump forward finds its place ready. 0 prepares only as far as above.",
            default: || json!(600),
            min: Some(0),
            max: Some(7200),
        },
        SettingDef {
            key: "streaming.sdr_versions",
            kind: SettingKind::Bool,
            group: "Streaming",
            label: "Make an SDR version of a movie that looks pale",
            help: "Only where this server is too slow to change the colours of an HLG movie while it plays. The first person sees it pale; then a second file is made beside it, while nobody watches, and is used from then on.",
            default: || json!(true),
            min: None,
            max: None,
        },
        SettingDef {
            key: "streaming.skip_by_sound",
            kind: SettingKind::Bool,
            group: "Streaming",
            label: "Find openings and credits by their sound",
            help: "At night AlphaReign listens to the beginning and the end of the episodes of a season and finds what is the same in them, so that a player can skip it. Nothing leaves this computer. It works at the lowest priority, one episode at a time, and stops while somebody watches.",
            default: || json!(true),
            min: None,
            max: None,
        },
        SettingDef {
            key: "streaming.night_from_hour",
            kind: SettingKind::Int,
            group: "Streaming",
            label: "The night starts at (hour, 0 to 23)",
            help: "For work that can wait, such as finding openings and credits. By the clock of the machine AlphaReign runs on.",
            default: || json!(1),
            min: Some(0),
            max: Some(23),
        },
        SettingDef {
            key: "streaming.night_to_hour",
            kind: SettingKind::Int,
            group: "Streaming",
            label: "The last hour of the night (0 to 23)",
            help: "5 means until 5:59. An end before the start runs through midnight: from 23 to 4.",
            default: || json!(5),
            min: Some(0),
            max: Some(23),
        },
        SettingDef {
            key: "streaming.skip_service",
            kind: SettingKind::Bool,
            group: "Streaming",
            label: "Ask TheIntroDB for openings and credits",
            help: "For movies and episodes where neither the chapters nor the sound say it. TheIntroDB is a free service on the internet. It learns which movies and episodes you have, how long they are, and the address of your internet connection. Off: it is never asked, and what it said before is not used.",
            default: || json!(false),
            min: None,
            max: None,
        },
        SettingDef {
            key: "streaming.max_conversions",
            kind: SettingKind::Int,
            group: "Streaming",
            label: "Most video conversions at once",
            help: "0: as many as this computer can keep up with, measured at start. Streams that only repackage the file cost almost nothing and are not counted.",
            default: || json!(0),
            min: Some(0),
            max: Some(100),
        },
        SettingDef {
            key: "streaming.remote_max_mbps",
            kind: SettingKind::Int,
            group: "Streaming",
            label: "Most bitrate outside the home (Mb/s)",
            help: "For people who watch from outside the home network. 0: no limit. A user's own limit, when set, takes the place of this one.",
            default: || json!(8),
            min: Some(0),
            max: Some(1000),
        },
        SettingDef {
            key: "streaming.watched_percent",
            kind: SettingKind::Int,
            group: "Streaming",
            label: "Watched after (percent)",
            help: "An item counts as watched when someone has played this far into it, the same as a watch reported by Plex or Jellyfin.",
            default: || json!(90),
            min: Some(50),
            max: Some(100),
        },
    ]
}

#[derive(Clone)]
pub struct Settings {
    db: Db,
    cache: Arc<RwLock<HashMap<String, Value>>>,
    /// Settings given in the environment AlphaReign was started in. They go before what is stored
    /// and cannot be changed in the app.
    fixed: Arc<HashMap<String, Value>>,
}

/// The environment variable that sets a setting: `jit.keep_ahead` is `AR_JIT_KEEP_AHEAD`.
/// The same name with `_FILE` at the end names a file that holds the value.
pub fn env_name(key: &str) -> String {
    format!("AR_{}", key.replace('.', "_").to_uppercase())
}

/// Every setting with its variable, its kind, its default and what it is for. Secrets have no default shown.
pub fn env_list() -> Vec<(String, &'static SettingDef)> {
    definitions().iter().map(|def| (env_name(def.key), def)).collect()
}

/// A value from the environment as the kind the setting wants.
fn from_env_text(def: &SettingDef, text: &str) -> DbResult<Value> {
    let bad =
        |reason: &str| DbError::InvalidSetting { key: env_name(def.key), reason: format!("{reason} (it is {text:?})") };
    let value = match def.kind {
        SettingKind::Bool => match text.trim().to_lowercase().as_str() {
            "true" | "1" | "yes" | "on" => json!(true),
            "false" | "0" | "no" | "off" => json!(false),
            _ => return Err(bad("must be true or false")),
        },
        SettingKind::Int => json!(text.trim().parse::<i64>().map_err(|_| bad("must be a whole number"))?),
        SettingKind::Text | SettingKind::Secret => json!(text.trim()),
    };
    validate(def, &value).map_err(|error| match error {
        DbError::InvalidSetting { reason, .. } => DbError::InvalidSetting { key: env_name(def.key), reason },
        other => other,
    })?;
    Ok(value)
}

impl Settings {
    /// Load the stored settings, and over them the ones given in the environment.
    pub fn load(db: Db) -> DbResult<Self> {
        Self::load_with(db, |name| std::env::var(name).ok())
    }

    /// The same, with the environment given by `lookup`.
    pub fn load_with(db: Db, lookup: impl Fn(&str) -> Option<String>) -> DbResult<Self> {
        let mut fixed = HashMap::new();
        for def in definitions() {
            let name = env_name(def.key);
            // A value can also be in a file, which is how Docker hands over a secret.
            let text = match lookup(&name) {
                Some(text) => Some(text),
                None => match lookup(&format!("{name}_FILE")) {
                    Some(path) => {
                        Some(std::fs::read_to_string(path.trim()).map_err(|error| DbError::InvalidSetting {
                            key: format!("{name}_FILE"),
                            reason: format!("the file {} cannot be read: {error}", path.trim()),
                        })?)
                    }
                    None => None,
                },
            };
            if let Some(text) = text {
                fixed.insert(def.key.to_string(), from_env_text(def, &text)?);
            }
        }
        let fixed = Arc::new(fixed);
        let mut cache = HashMap::new();
        {
            let conn = db.read()?;
            let mut stmt = conn.prepare("SELECT key, value FROM setting")?;
            let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
            for row in rows {
                let (key, raw) = row?;
                if let Ok(value) = serde_json::from_str(&raw) {
                    cache.insert(key, value);
                }
            }
        }
        Ok(Self { db, cache: Arc::new(RwLock::new(cache)), fixed })
    }

    /// The environment variable a setting is fixed by, when it is.
    pub fn fixed_by(&self, key: &str) -> Option<String> {
        self.fixed.contains_key(key).then(|| env_name(key))
    }

    fn def(key: &str) -> DbResult<&'static SettingDef> {
        definitions().iter().find(|d| d.key == key).ok_or_else(|| DbError::UnknownSetting(key.to_string()))
    }

    /// The stored value, or the default when nothing is stored.
    pub fn get(&self, key: &str) -> DbResult<Value> {
        let def = Self::def(key)?;
        if let Some(value) = self.fixed.get(key) {
            return Ok(value.clone());
        }
        let cache = self.cache.read().unwrap_or_else(|p| p.into_inner());
        Ok(cache.get(key).cloned().unwrap_or_else(|| (def.default)()))
    }

    pub fn get_bool(&self, key: &str) -> bool {
        self.get(key).ok().and_then(|v| v.as_bool()).unwrap_or(false)
    }

    pub fn get_int(&self, key: &str) -> i64 {
        self.get(key).ok().and_then(|v| v.as_i64()).unwrap_or(0)
    }

    pub fn get_text(&self, key: &str) -> String {
        self.get(key).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default()
    }

    /// Validate and store a value.
    pub fn set(&self, key: &str, value: Value) -> DbResult<()> {
        let def = Self::def(key)?;
        if let Some(name) = self.fixed_by(key) {
            return Err(DbError::InvalidSetting {
                key: key.to_string(),
                reason: format!(
                    "is set by {name} or by alphareign.yaml where AlphaReign was started and cannot be changed here"
                ),
            });
        }
        // What a list of the settings shows in place of a secret, sent back: it stays what it is.
        if def.kind == SettingKind::Secret && value == HIDDEN {
            return Ok(());
        }
        // The same for the password in an address.
        let value = match value.as_str() {
            Some(sent) if is_address(key) => json!(
                crate::address::kept(sent, &self.get_text(key))
                    .map_err(|why| { DbError::InvalidSetting { key: key.to_string(), reason: why.to_string() } })?
            ),
            _ => value,
        };
        validate(def, &value)?;
        let value = chosen(def, value)?;
        let raw = serde_json::to_string(&value)?;
        {
            let conn = self.db.write();
            conn.execute(
                "INSERT INTO setting (key, value, updated_at) VALUES (?1, ?2, ?3)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
                rusqlite::params![key, raw, now()],
            )?;
            self.cache.write().unwrap_or_else(|p| p.into_inner()).insert(key.to_string(), value);
        }
        Ok(())
    }

    /// All settings with their current values. Secrets are masked, also the password in an address.
    pub fn list(&self) -> Vec<Value> {
        let sections = sections();
        let section = |group| sections.iter().find(|s| s.groups.iter().any(|g| g.name == group)).map(|s| s.id);
        definitions()
            .iter()
            .map(|def| {
                let value = self.get(def.key).unwrap_or(Value::Null);
                let shown = if def.kind == SettingKind::Secret {
                    match value.as_str() {
                        Some(s) if !s.is_empty() => json!(HIDDEN),
                        _ => json!(""),
                    }
                } else if is_address(def.key) {
                    json!(crate::address::shown(value.as_str().unwrap_or_default()))
                } else {
                    value
                };
                json!({
                    "key": def.key,
                    "kind": def.kind,
                    "group": def.group,
                    "section": section(def.group),
                    "label": def.label,
                    "advanced": ADVANCED.contains(&def.key),
                    "fixedBy": self.fixed_by(def.key),
                    "help": def.help,
                    "min": def.min,
                    "max": def.max,
                    "format": of(FORMATS, def.key),
                    "choices": of(CHOICES, def.key).map(|all| {
                        all.iter().map(|(value, label)| json!({"value": value, "label": label})).collect::<Vec<_>>()
                    }),
                    "restart": RESTART.contains(&def.key),
                    "default": if def.kind == SettingKind::Secret { json!("") } else { (def.default)() },
                    "value": shown,
                })
            })
            .collect()
    }
}

fn validate(def: &SettingDef, value: &Value) -> DbResult<()> {
    let bad = |reason: String| DbError::InvalidSetting { key: def.key.to_string(), reason };
    match def.kind {
        SettingKind::Bool => {
            if !value.is_boolean() {
                return Err(bad("expected true or false".into()));
            }
        }
        SettingKind::Int => {
            let n = value.as_i64().ok_or_else(|| bad("expected a whole number".into()))?;
            if let Some(min) = def.min.filter(|min| n < *min) {
                return Err(bad(format!("must be at least {min}")));
            }
            if let Some(max) = def.max.filter(|max| n > *max) {
                return Err(bad(format!("must be at most {max}")));
            }
        }
        SettingKind::Text | SettingKind::Secret => {
            let s = value.as_str().ok_or_else(|| bad("expected text".into()))?;
            if let Some(max) = def.max.filter(|max| s.chars().count() as i64 > *max) {
                return Err(bad(format!("must be at most {max} characters")));
            }
        }
    }
    Ok(())
}

/// One of the choices, where there are some, however it was written. What is stored already, or given where
/// AlphaReign was started, is not held to it: that must not keep it from starting.
fn chosen(def: &SettingDef, value: Value) -> DbResult<Value> {
    let (Some(all), Some(text)) = (of(CHOICES, def.key), value.as_str()) else { return Ok(value) };
    let several = of(FORMATS, def.key) == Some("list");
    let text = text.trim().to_lowercase();
    let named: Vec<&str> =
        if several { text.split(',').map(str::trim).filter(|v| !v.is_empty()).collect() } else { vec![&text] };
    if let Some(wrong) = named.iter().find(|v| all.iter().all(|(known, _)| known != *v)) {
        let known: Vec<&str> = all.iter().map(|(known, _)| *known).collect();
        let reason = format!("cannot be \u{201c}{wrong}\u{201d}; it is one of: {}", known.join(", "));
        return Err(DbError::InvalidSetting { key: def.key.to_string(), reason });
    }
    Ok(json!(named.join(", ")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_then_stored_values() {
        let settings = Settings::load(Db::open_temp().unwrap()).unwrap();
        assert!(!settings.get_bool("jit.enabled"));
        assert_eq!(settings.get_int("jit.keep_ahead"), 3);
        settings.set("jit.enabled", json!(true)).unwrap();
        assert!(settings.get_bool("jit.enabled"));
    }

    #[test]
    fn refuses_unknown_keys_and_bad_values() {
        let settings = Settings::load(Db::open_temp().unwrap()).unwrap();
        assert!(matches!(settings.set("nope", json!(1)), Err(DbError::UnknownSetting(_))));
        assert!(settings.set("jit.keep_ahead", json!("three")).is_err());
        assert!(settings.set("jit.keep_ahead", json!(0)).is_err());
        assert!(settings.set("jit.keep_ahead", json!(5)).is_ok());
    }

    #[test]
    fn everything_an_app_needs_to_draw_the_settings_is_there() {
        let shown: Vec<&str> = sections().iter().flat_map(|s| s.groups.iter().map(|g| g.name)).collect();
        for def in definitions() {
            assert_eq!(shown.iter().filter(|g| **g == def.group).count(), 1, "{} is in one section", def.group);
            assert!(!def.label.is_empty() && !def.help.is_empty(), "{}", def.key);
            if let Some(choices) = of(CHOICES, def.key) {
                let value = (def.default)();
                let words: Vec<&str> = value.as_str().unwrap().split(", ").collect();
                assert!(words.iter().all(|w| choices.iter().any(|(v, _)| v == w)), "the default of {}", def.key);
            }
            let says = ["restart", "started again", "AlphaReign again"].iter().any(|w| def.help.contains(w));
            assert_eq!(RESTART.contains(&def.key), says, "{} says what its help says", def.key);
            assert_eq!(
                of(FORMATS, def.key) == Some("hour"),
                def.label.contains("hour,") || def.label.contains("hour of")
            );
        }
        assert!(shown.iter().all(|g| definitions().iter().any(|d| d.group == *g)));
        let named = FORMATS.iter().map(|f| f.0).chain(CHOICES.iter().map(|c| c.0));
        for key in named.chain(RESTART.iter().copied()).chain(ADVANCED.iter().copied()) {
            assert!(Settings::def(key).is_ok(), "{key}");
        }
    }

    #[test]
    fn a_choice_is_one_of_those_there_are() {
        let settings = Settings::load(Db::open_temp().unwrap()).unwrap();
        settings.set("streaming.hardware", json!(" QSV ")).unwrap();
        assert_eq!(settings.get_text("streaming.hardware"), "qsv");
        let refused = settings.set("streaming.hardware", json!("cuda")).unwrap_err().to_string();
        assert!(refused.contains("cuda") && refused.contains("nvenc"), "{refused}");
        settings.set("music.album_kinds", json!("album,Live")).unwrap();
        assert_eq!(settings.get_text("music.album_kinds"), "album, live");
        assert!(settings.set("music.album_kinds", json!("album, tape")).is_err());
        assert!(settings.set("subtitles.hearing_impaired", json!("")).is_err());
    }

    #[test]
    fn a_secret_that_is_sent_back_as_it_was_shown_stays() {
        let settings = Settings::load(Db::open_temp().unwrap()).unwrap();
        settings.set("metadata.tmdb_api_key", json!("a-made-up-key")).unwrap();
        settings.set("metadata.tmdb_api_key", json!("********")).unwrap();
        assert_eq!(settings.get_text("metadata.tmdb_api_key"), "a-made-up-key");
    }

    #[test]
    fn the_environment_goes_before_what_is_stored_and_cannot_be_changed() {
        let db = Db::open_temp().unwrap();
        Settings::load_with(db.clone(), |_| None).unwrap().set("jit.keep_ahead", json!(5)).unwrap();
        let secret = db.path().parent().unwrap().join("tmdb-key");
        std::fs::write(&secret, "abc123\n").unwrap();
        let secret_path = secret.display().to_string();
        let settings = Settings::load_with(db.clone(), |name| match name {
            "AR_JIT_KEEP_AHEAD" => Some("3".into()),
            "AR_JIT_ENABLED" => Some("off".into()),
            "AR_METADATA_TMDB_API_KEY_FILE" => Some(secret_path.clone()),
            _ => None,
        })
        .unwrap();
        assert_eq!(settings.get_int("jit.keep_ahead"), 3);
        assert!(!settings.get_bool("jit.enabled"));
        assert_eq!(settings.get_text("metadata.tmdb_api_key"), "abc123");
        assert!(settings.set("jit.keep_ahead", json!(7)).unwrap_err().to_string().contains("AR_JIT_KEEP_AHEAD"));
        let listed = settings.list();
        let row = |key: &str| listed.iter().find(|s| s["key"] == key).unwrap().clone();
        assert_eq!(row("jit.keep_ahead")["fixedBy"], "AR_JIT_KEEP_AHEAD");
        assert_eq!(row("metadata.tmdb_api_key")["value"], "********");
        assert!(row("general.instance_name")["fixedBy"].is_null());
        // A value that is no number, or out of range, stops AlphaReign from starting, and says which variable.
        let bad = |value: &'static str| {
            Settings::load_with(db.clone(), move |name| (name == "AR_JIT_KEEP_AHEAD").then(|| value.to_string()))
                .err()
                .map(|e| e.to_string())
                .unwrap_or_default()
        };
        assert!(bad("many").contains("AR_JIT_KEEP_AHEAD"));
        assert!(bad("-4").contains("AR_JIT_KEEP_AHEAD"));
        assert_eq!(env_name("subtitles.opensubtitles_api_key"), "AR_SUBTITLES_OPENSUBTITLES_API_KEY");
    }

    #[test]
    fn values_survive_a_reload_and_secrets_are_masked() {
        let db = Db::open_temp().unwrap();
        let settings = Settings::load(db.clone()).unwrap();
        settings.set("general.api_key", json!("abc123")).unwrap();
        let reloaded = Settings::load(db).unwrap();
        assert_eq!(reloaded.get_text("general.api_key"), "abc123");
        let listed = reloaded.list();
        let row = listed.iter().find(|r| r["key"] == "general.api_key").unwrap();
        assert_eq!(row["value"], "********");
    }
}
