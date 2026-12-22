//! The AniDB UDP API: sign in once, keep the session, ask about files.
//!
//! AniDB is strict with programs. This client never sends more than one packet in four
//! seconds, keeps one session open for as long as AlphaReign runs, and stops asking for a while
//! when AniDB says it is banned or busy.

use std::sync::Arc;
use std::time::{Duration, Instant};

use aes::Aes128;
use aes::cipher::{BlockCipherDecrypt, BlockCipherEncrypt, KeyInit};
use ar_db::Settings;
use md5::{Digest, Md5};
use serde::Serialize;
use tokio::net::UdpSocket;
use tokio::sync::Mutex;

const SERVER: &str = "api.anidb.net:9000";
/// AniDB allows one packet every four seconds over a long time.
const PACE: Duration = Duration::from_secs(4);
const ANSWER_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Debug, thiserror::Error)]
pub enum AniDbError {
    #[error("AniDB is not set up: {0}")]
    NotConfigured(String),
    #[error("AniDB did not answer: {0}")]
    Unreachable(String),
    #[error("AniDB refused: {0}")]
    Refused(String),
    #[error("AniDB has banned this client or address for now: {0}")]
    Banned(String),
    #[error("AniDB sent an answer AlphaReign cannot read: {0}")]
    BadAnswer(String),
}

/// What AniDB knows about one file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileInfo {
    pub fid: i64,
    pub aid: i64,
    pub eid: i64,
    pub gid: i64,
    pub anime_romaji: String,
    pub anime_english: String,
    /// The episode's number as AniDB writes it: "12", or "S1" for a special.
    pub episode_number: String,
    pub episode_name: String,
    pub group_name: String,
    pub group_short: String,
}

/// What AniDB knows about one anime, for a series that no other source has.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AnimeInfo {
    pub aid: i64,
    /// The first year, as in "2023" or "2023-2024".
    pub year: Option<i64>,
    /// "TV Series", "Movie", "OVA", "Web" and so on.
    pub kind: String,
    pub romaji: String,
    pub english: String,
    /// How many normal episodes it has; for one that still runs, the highest number so far.
    pub episodes: i64,
    /// Seconds since 1970 of the first and the last airing. 0 when AniDB does not know.
    pub aired_at: i64,
    pub ended_at: i64,
    /// The file name of its picture at AniDB.
    pub picture: String,
}

/// One normal episode of an anime at AniDB.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EpisodeInfo {
    pub number: i64,
    pub name: String,
    pub minutes: i64,
    /// Seconds since 1970 of its airing. 0 when AniDB does not know.
    pub aired_at: i64,
}

/// Read the one line of data of an ANIME answer asked for with [`ANIME_MASK`].
pub fn parse_anime(line: &str) -> AnimeInfo {
    let fields: Vec<String> = line.split('|').map(unescape).collect();
    let number = |index: usize| fields.get(index).and_then(|f| f.trim().parse::<i64>().ok()).unwrap_or(0);
    let word = |index: usize| fields.get(index).map(|f| f.trim().to_string()).unwrap_or_default();
    AnimeInfo {
        aid: number(0),
        year: word(1).split('-').next().and_then(|y| y.parse().ok()),
        kind: word(2),
        romaji: word(3),
        english: word(4),
        episodes: number(5).max(number(6)),
        aired_at: number(7),
        ended_at: number(8),
        picture: word(9),
    }
}

/// Read the one line of data of an EPISODE answer:
/// `eid|aid|length|rating|votes|epno|english|romaji|kanji|aired|type`.
pub fn parse_episode(line: &str) -> Option<EpisodeInfo> {
    let fields: Vec<String> = line.split('|').map(unescape).collect();
    let word = |index: usize| fields.get(index).map(|f| f.trim().to_string()).unwrap_or_default();
    // A special has a letter in front of its number; only normal episodes are taken.
    let number: i64 = word(5).parse().ok()?;
    let name = [word(6), word(7), word(8)].into_iter().find(|n| !n.is_empty()).unwrap_or_default();
    Some(EpisodeInfo { number, name, minutes: word(2).parse().unwrap_or(0), aired_at: word(9).parse().unwrap_or(0) })
}

/// Anime id, year, type; romaji and English name; episodes, highest episode number, air date,
/// end date, picture name.
const ANIME_MASK: &str = "b0a0da00000000";

#[derive(Default)]
struct State {
    socket: Option<UdpSocket>,
    session: Option<String>,
    /// Set once the session is encrypted with the UDP API key.
    key: Option<[u8; 16]>,
    last_sent: Option<Instant>,
    /// AniDB asked for quiet until then.
    quiet_until: Option<Instant>,
    tag: u32,
}

impl State {
    /// Forget the session, its key and its connection.
    fn sign_off(&mut self) {
        self.session = None;
        self.key = None;
        self.socket = None;
    }
}

#[derive(Clone)]
pub struct AniDb {
    settings: Settings,
    server: String,
    state: Arc<Mutex<State>>,
}

/// One answer: the code, the rest of its first line, and the data lines.
struct Answer {
    code: u16,
    text: String,
    lines: Vec<String>,
}

fn escape(value: &str) -> String {
    value.replace('&', "&amp;").replace('\n', "<br />")
}

fn unescape(value: &str) -> String {
    value.replace("<br />", "\n").replace('`', "'").replace("&amp;", "&")
}

fn crypt(key: &[u8; 16], data: &[u8], encrypt: bool) -> Option<Vec<u8>> {
    let cipher = Aes128::new(key.into());
    if encrypt {
        // Pad to whole blocks, each pad byte saying how many there are.
        let pad = 16 - data.len() % 16;
        let mut out = data.to_vec();
        out.extend(std::iter::repeat_n(pad as u8, pad));
        for block in out.as_chunks_mut::<16>().0 {
            cipher.encrypt_block(block.into());
        }
        Some(out)
    } else {
        if data.is_empty() || !data.len().is_multiple_of(16) {
            return None;
        }
        let mut out = data.to_vec();
        for block in out.as_chunks_mut::<16>().0 {
            cipher.decrypt_block(block.into());
        }
        let pad = *out.last()? as usize;
        if pad == 0 || pad > 16 || pad > out.len() || !out[out.len() - pad..].iter().all(|&b| b == pad as u8) {
            return None;
        }
        out.truncate(out.len() - pad);
        Some(out)
    }
}

impl AniDb {
    pub fn new(settings: Settings) -> Self {
        let server = std::env::var("AR_ANIDB_SERVER").unwrap_or_else(|_| SERVER.to_string());
        Self { settings, server, state: Arc::default() }
    }

    /// The same, asking the AniDB server at this address. For tests.
    pub fn with_server(settings: Settings, server: &str) -> Self {
        Self { settings, server: server.to_string(), state: Arc::default() }
    }

    /// True when anime files are to be hashed and asked about ("anidb.enabled") and the account
    /// and client are filled in.
    pub fn is_configured(&self) -> bool {
        self.settings.get_bool("anidb.enabled") && self.has_account()
    }

    /// True when the AniDB user name, password and client name are filled in.
    pub fn has_account(&self) -> bool {
        ["anidb.username", "anidb.password", "anidb.client"]
            .iter()
            .all(|key| !self.settings.get_text(key).trim().is_empty())
    }

    /// Why titles cannot be added and updated from AniDB now, or `None` when they can. Separate
    /// from hashing files: a person may add anime from AniDB without hashing anything.
    pub fn why_no_titles(&self) -> Option<String> {
        if !self.has_account() {
            Some("AniDB is not filled in: add the user name, password and client name under Settings, Anime".into())
        } else if !self.settings.get_bool("anidb.add_titles") {
            Some("“Add and update titles from AniDB” is off under Settings, Anime".into())
        } else {
            None
        }
    }

    /// Send one command and wait for its answer. Keeps the pace, and encrypts once a key is set.
    async fn exchange(
        &self,
        state: &mut State,
        command: &str,
        parameters: &[(&str, String)],
    ) -> Result<Answer, AniDbError> {
        if let Some(until) = state.quiet_until {
            if Instant::now() < until {
                return Err(AniDbError::Banned(format!(
                    "AlphaReign waits another {} minutes before it asks again",
                    (until - Instant::now()).as_secs() / 60 + 1
                )));
            }
            state.quiet_until = None;
        }
        if state.socket.is_none() {
            let socket = UdpSocket::bind("0.0.0.0:0").await.map_err(|e| AniDbError::Unreachable(e.to_string()))?;
            socket.connect(&self.server).await.map_err(|e| AniDbError::Unreachable(e.to_string()))?;
            state.socket = Some(socket);
        }
        if let Some(last) = state.last_sent
            && last.elapsed() < PACE
        {
            tokio::time::sleep(PACE - last.elapsed()).await;
        }
        state.tag = state.tag.wrapping_add(1);
        let tag = format!("ar{}", state.tag);
        let mut packet = command.to_string();
        let mut all: Vec<(&str, String)> = parameters.to_vec();
        if let Some(session) = &state.session
            && command != "AUTH"
            && command != "ENCRYPT"
        {
            all.push(("s", session.clone()));
        }
        all.push(("tag", tag.clone()));
        packet.push(' ');
        packet.push_str(&all.iter().map(|(k, v)| format!("{k}={}", escape(v))).collect::<Vec<_>>().join("&"));
        let bytes = match &state.key {
            Some(key) => crypt(key, packet.as_bytes(), true)
                .ok_or_else(|| AniDbError::BadAnswer("the packet could not be encrypted".into()))?,
            None => packet.into_bytes(),
        };
        let socket = state.socket.as_ref().expect("made above");
        socket.send(&bytes).await.map_err(|e| AniDbError::Unreachable(e.to_string()))?;
        state.last_sent = Some(Instant::now());

        let mut buffer = vec![0u8; 4096];
        let deadline = Instant::now() + ANSWER_TIMEOUT;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let read = tokio::time::timeout(left, socket.recv(&mut buffer))
                .await
                .map_err(|_| AniDbError::Unreachable("no answer in 20 seconds".into()))?
                .map_err(|e| AniDbError::Unreachable(e.to_string()))?;
            let raw = &buffer[..read];
            // Errors about the session itself come unencrypted even on an encrypted session.
            let plain = match &state.key {
                Some(key) => crypt(key, raw, false)
                    .filter(|bytes| std::str::from_utf8(bytes).is_ok())
                    .unwrap_or_else(|| raw.to_vec()),
                None => raw.to_vec(),
            };
            let text = String::from_utf8_lossy(&plain).into_owned();
            let mut lines = text.lines();
            let first = lines.next().unwrap_or_default().trim();
            // An answer to an older packet that came late is not ours.
            let rest = match first.strip_prefix(&tag) {
                Some(rest) => rest.trim_start(),
                None if first.starts_with("ar") => continue,
                None => first,
            };
            let (code, message) = rest.split_once(' ').unwrap_or((rest, ""));
            let code: u16 = code.parse().map_err(|_| AniDbError::BadAnswer(first.chars().take(80).collect()))?;
            match code {
                555 => {
                    state.quiet_until = Some(Instant::now() + Duration::from_secs(2 * 3600));
                    state.sign_off();
                    return Err(AniDbError::Banned(message.to_string()));
                }
                600..=604 => {
                    // Out of service, busy, timeout: leave AniDB alone for a while.
                    state.quiet_until = Some(Instant::now() + Duration::from_secs(30 * 60));
                    return Err(AniDbError::Unreachable(format!("{code} {message}")));
                }
                _ => {}
            }
            return Ok(Answer { code, text: message.to_string(), lines: lines.map(str::to_string).collect() });
        }
    }

    /// Make sure there is a session.
    async fn sign_in(&self, state: &mut State) -> Result<(), AniDbError> {
        if state.session.is_some() {
            return Ok(());
        }
        let done = self.start_session(state).await;
        if done.is_err() {
            // A half-made session leaves nothing: its key would make the next try unreadable.
            state.sign_off();
        }
        done
    }

    /// Encrypt when a UDP API key is set, then sign in.
    async fn start_session(&self, state: &mut State) -> Result<(), AniDbError> {
        let need = |key: &str, what: &str| {
            let value = self.settings.get_text(key);
            if value.trim().is_empty() {
                Err(AniDbError::NotConfigured(format!("{what} is missing")))
            } else {
                Ok(value)
            }
        };
        let username = need("anidb.username", "the user name")?.to_lowercase();
        let password = need("anidb.password", "the password")?;
        let client = need("anidb.client", "the client name")?;
        let version = self.settings.get_int("anidb.client_version").max(1).to_string();
        let api_key = self.settings.get_text("anidb.udp_api_key");
        if !api_key.is_empty() && state.key.is_none() {
            let answer = self.exchange(state, "ENCRYPT", &[("user", username.clone()), ("type", "1".into())]).await?;
            match answer.code {
                209 => {
                    let salt = answer.text.split_whitespace().next().unwrap_or_default();
                    let digest: [u8; 16] = Md5::digest(format!("{api_key}{salt}").as_bytes()).into();
                    state.key = Some(digest);
                }
                309 | 394 => {
                    return Err(AniDbError::Refused("the account has no UDP API key set in its AniDB profile".into()));
                }
                code => {
                    return Err(AniDbError::Refused(format!("encryption was not started ({code} {})", answer.text)));
                }
            }
        }
        let answer = self
            .exchange(
                state,
                "AUTH",
                &[
                    ("user", username),
                    ("pass", password),
                    ("protover", "3".into()),
                    ("client", client),
                    ("clientver", version),
                    ("enc", "UTF8".into()),
                ],
            )
            .await?;
        match answer.code {
            200 | 201 => {
                state.session = answer.text.split_whitespace().next().map(str::to_string);
                if state.session.is_none() {
                    return Err(AniDbError::BadAnswer("no session after the sign-in".into()));
                }
                Ok(())
            }
            500 => Err(AniDbError::Refused("the user name or password is wrong".into())),
            503 => Err(AniDbError::Refused("the client version is too old for AniDB".into())),
            504 => Err(AniDbError::Banned(format!("the client is banned: {}", answer.text))),
            505 => Err(AniDbError::Refused("AniDB did not understand the sign-in".into())),
            code => Err(AniDbError::Refused(format!("{code} {}", answer.text))),
        }
    }

    /// Send a command inside the session. A session AniDB no longer knows is made again, once.
    async fn in_session(&self, command: &str, parameters: &[(&str, String)]) -> Result<Answer, AniDbError> {
        let mut state = self.state.lock().await;
        self.sign_in(&mut state).await?;
        let answer = self.exchange(&mut state, command, parameters).await?;
        if matches!(answer.code, 501 | 502 | 506) || (state.key.is_some() && matches!(answer.code, 505 | 598)) {
            state.session = None;
            state.key = None;
            state.socket = None;
            self.sign_in(&mut state).await?;
            return self.exchange(&mut state, command, parameters).await;
        }
        Ok(answer)
    }

    /// Sign in and say so. Used by the test button.
    pub async fn test(&self) -> Result<String, AniDbError> {
        {
            // Changed settings must be tried afresh.
            let mut state = self.state.lock().await;
            if state.session.is_some() {
                let _ = self.exchange(&mut state, "LOGOUT", &[]).await;
            }
            state.session = None;
            state.key = None;
            state.socket = None;
        }
        let answer = self.in_session("UPTIME", &[]).await?;
        let encrypted = self.state.lock().await.key.is_some();
        match answer.code {
            208 => Ok(if encrypted {
                "Signed in to AniDB, with the session encrypted.".into()
            } else {
                "Signed in to AniDB. Add your UDP API key to encrypt the session.".into()
            }),
            code => Err(AniDbError::Refused(format!("{code} {}", answer.text))),
        }
    }

    /// Ask AniDB about a file by its size and ED2K hash. `None` when AniDB does not know the file.
    pub async fn file(&self, size_bytes: u64, ed2k: &str) -> Result<Option<FileInfo>, AniDbError> {
        // File: anime, episode and group ids. Anime: romaji and English name, episode number and
        // name, group name and short name.
        let answer = self
            .in_session(
                "FILE",
                &[
                    ("size", size_bytes.to_string()),
                    ("ed2k", ed2k.to_lowercase()),
                    ("fmask", "7000000000".into()),
                    ("amask", "00A0C0C0".into()),
                ],
            )
            .await?;
        match answer.code {
            220 => {
                let line =
                    answer.lines.first().ok_or_else(|| AniDbError::BadAnswer("a file answer with no data".into()))?;
                let fields: Vec<String> = line.split('|').map(unescape).collect();
                let number = |index: usize| fields.get(index).and_then(|f| f.parse::<i64>().ok()).unwrap_or(0);
                let word = |index: usize| fields.get(index).cloned().unwrap_or_default();
                Ok(Some(FileInfo {
                    fid: number(0),
                    aid: number(1),
                    eid: number(2),
                    gid: number(3),
                    anime_romaji: word(4),
                    anime_english: word(5),
                    episode_number: word(6),
                    episode_name: word(7),
                    group_name: word(8),
                    group_short: word(9),
                }))
            }
            320 => Ok(None),
            // Several files fit: AniDB lists their ids. That does not happen for a size and hash.
            322 => Ok(None),
            code => Err(AniDbError::Refused(format!("{code} {}", answer.text))),
        }
    }

    /// Put a file in the account's MyList, as being on disk. True when it was added now.
    pub async fn mylist_add(&self, fid: i64) -> Result<bool, AniDbError> {
        let answer = self.in_session("MYLISTADD", &[("fid", fid.to_string()), ("state", "1".into())]).await?;
        match answer.code {
            210 => Ok(true),
            310 => Ok(false),
            code => Err(AniDbError::Refused(format!("{code} {}", answer.text))),
        }
    }

    /// Say in the account's MyList that a file is not on disk any more. A file that is not in
    /// the list needs no change.
    pub async fn mylist_deleted(&self, fid: i64) -> Result<(), AniDbError> {
        // State 3 is "deleted" at AniDB.
        let fields = [("fid", fid.to_string()), ("state", "3".to_string()), ("edit", "1".to_string())];
        let answer = self.in_session("MYLISTADD", &fields).await?;
        match answer.code {
            311 | 411 => Ok(()),
            code => Err(AniDbError::Refused(format!("{code} {}", answer.text))),
        }
    }

    /// Mark a file as watched in the account's MyList, adding it when it is not there yet.
    /// `on_disk` says whether AlphaReign still has the file.
    pub async fn mylist_viewed(&self, fid: i64, viewed_at: i64, on_disk: bool) -> Result<(), AniDbError> {
        let fields = |edit: bool| {
            let mut fields = vec![
                ("fid", fid.to_string()),
                ("state", if on_disk { "1" } else { "3" }.to_string()),
                ("viewed", "1".to_string()),
                ("viewdate", viewed_at.to_string()),
            ];
            if edit {
                fields.push(("edit", "1".to_string()));
            }
            fields
        };
        let answer = self.in_session("MYLISTADD", &fields(false)).await?;
        match answer.code {
            210 => Ok(()),
            // It is in the list already: change the entry.
            310 => match self.in_session("MYLISTADD", &fields(true)).await? {
                answer if answer.code == 311 => Ok(()),
                answer => Err(AniDbError::Refused(format!("{} {}", answer.code, answer.text))),
            },
            code => Err(AniDbError::Refused(format!("{code} {}", answer.text))),
        }
    }

    /// The names AniDB has for an anime: its main name, the English one, and its short names
    /// and synonyms. Empty when AniDB does not know the anime.
    pub async fn anime_names(&self, aid: i64) -> Result<Vec<String>, AniDbError> {
        // Anime id; then romaji name, English name, other name, short names, synonyms.
        let answer = self.in_session("ANIME", &[("aid", aid.to_string()), ("amask", "80bc0000000000".into())]).await?;
        match answer.code {
            230 => {
                let line =
                    answer.lines.first().ok_or_else(|| AniDbError::BadAnswer("an anime answer with no data".into()))?;
                let mut names: Vec<String> = Vec::new();
                // The first field is the id. A list field holds several names, divided by '.
                for field in line.split('|').skip(1) {
                    for name in field.split('\'').map(unescape) {
                        let name = name.trim().to_string();
                        if !name.is_empty() && !names.contains(&name) {
                            names.push(name);
                        }
                    }
                }
                Ok(names)
            }
            330 => Ok(Vec::new()),
            code => Err(AniDbError::Refused(format!("{code} {}", answer.text))),
        }
    }

    /// What AniDB knows about an anime. `None` when it does not know the anime.
    pub async fn anime(&self, aid: i64) -> Result<Option<AnimeInfo>, AniDbError> {
        let answer = self.in_session("ANIME", &[("aid", aid.to_string()), ("amask", ANIME_MASK.into())]).await?;
        match answer.code {
            230 => {
                let line =
                    answer.lines.first().ok_or_else(|| AniDbError::BadAnswer("an anime answer with no data".into()))?;
                Ok(Some(parse_anime(line)))
            }
            330 => Ok(None),
            code => Err(AniDbError::Refused(format!("{code} {}", answer.text))),
        }
    }

    /// One normal episode of an anime by its number. `None` when AniDB has no such episode yet.
    pub async fn episode(&self, aid: i64, number: i64) -> Result<Option<EpisodeInfo>, AniDbError> {
        let answer = self.in_session("EPISODE", &[("aid", aid.to_string()), ("epno", number.to_string())]).await?;
        match answer.code {
            240 => Ok(answer.lines.first().and_then(|line| parse_episode(line))),
            340 => Ok(None),
            code => Err(AniDbError::Refused(format!("{code} {}", answer.text))),
        }
    }

    /// End the session. Call when AlphaReign stops.
    pub async fn sign_out(&self) {
        let mut state = self.state.lock().await;
        if state.session.is_some() {
            let _ = self.exchange(&mut state, "LOGOUT", &[]).await;
            state.session = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_packet_is_encrypted_and_read_back() {
        let key: [u8; 16] = Md5::digest(b"keysalt").into();
        for text in ["PING", "FILE size=1&ed2k=abc&s=xyz", "exactly-16-bytes"] {
            let secret = crypt(&key, text.as_bytes(), true).unwrap();
            assert_eq!(secret.len() % 16, 0);
            assert_ne!(secret, text.as_bytes());
            assert_eq!(crypt(&key, &secret, false).unwrap(), text.as_bytes());
        }
        assert!(crypt(&key, b"not a whole block", false).is_none());
    }

    #[test]
    fn text_is_escaped_both_ways() {
        assert_eq!(escape("a&b\nc"), "a&amp;b<br />c");
        assert_eq!(unescape("It`s a<br />title &amp; more"), "It's a\ntitle & more");
    }
}

#[cfg(test)]
mod anime_tests {
    use super::*;

    #[test]
    fn an_anime_answer_is_read() {
        let info = parse_anime(
            "17906|2023-2024|TV Series|Kimi no Koto ga`s|The 100 Girlfriends|12|12|1696723200|1703376000|291445.jpg",
        );
        assert_eq!(info.aid, 17906);
        assert_eq!(info.year, Some(2023));
        assert_eq!((info.kind.as_str(), info.episodes), ("TV Series", 12));
        assert_eq!((info.romaji.as_str(), info.english.as_str()), ("Kimi no Koto ga's", "The 100 Girlfriends"));
        assert_eq!((info.aired_at, info.ended_at, info.picture.as_str()), (1696723200, 1703376000, "291445.jpg"));
        // One that still runs says 0 episodes; the highest number so far counts.
        assert_eq!(parse_anime("5|2026|TV Series|A|B|0|7|1|0|x.jpg").episodes, 7);
    }

    #[test]
    fn an_episode_answer_is_read_and_a_special_is_left_out() {
        let episode = parse_episode("1|17906|24|750|2|03|The Third|Dai San|第三|1697932800|1").unwrap();
        assert_eq!(
            (episode.number, episode.name.as_str(), episode.minutes, episode.aired_at),
            (3, "The Third", 24, 1697932800)
        );
        // With no English name the romaji one is taken.
        assert_eq!(parse_episode("1|2|24|0|0|1||Hajimari||0|1").unwrap().name, "Hajimari");
        assert_eq!(parse_episode("1|2|24|0|0|S1|Special|||0|2"), None);
    }
}
