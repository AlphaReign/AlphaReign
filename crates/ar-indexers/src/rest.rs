//! Releases that failed and rest for a while (docs/nightly-search.md, *What failed is not taken again at once*). It is looked at
//! each time releases are read, so that every search, by day and by night, goes by the same.

use std::collections::HashSet;

use super::*;

/// How long a torrent rests that no peer answered for. A swarm that is gone rarely comes back within days, and each try holds a
/// place for half an hour; a week is also the first wait of the night for what it finds nothing for.
pub const NO_PEERS_REST_SECS: i64 = 7 * 86_400;
/// One that was published so lately may only be at its beginning: it rests like any other failure of the moment.
const FRESH_SECS: i64 = 2 * 86_400;

/// The start of the sentence at a release that rests. The stored one is from the last search; what holds is looked at again.
pub(super) const RESTS: &str = "It failed to download a short while ago";

/// A torrent by what tells it from others: its info hash where the link has it, and its name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Torrent {
    pub hash: Option<String>,
    pub key: String,
}

impl Torrent {
    pub fn of(link: &str, title: &str) -> Self {
        Self { hash: hash_in(link), key: name_key(title) }
    }
}

/// The info hash of a magnet link, in small hexadecimal digits.
fn hash_in(link: &str) -> Option<String> {
    let after = link.split_once("btih:")?.1;
    let hash: String = after.chars().take_while(char::is_ascii_alphanumeric).collect::<String>().to_lowercase();
    match hash.len() {
        40 if hash.chars().all(|c| c.is_ascii_hexdigit()) => Some(hash),
        // The older way to write it: 32 letters and digits of five bits each.
        32 => {
            let bits = hash.chars().map(|c| "abcdefghijklmnopqrstuvwxyz234567".find(c));
            let bits: String = bits.map(|n| n.map(|n| format!("{n:05b}"))).collect::<Option<_>>()?;
            let digit = |at: usize| u8::from_str_radix(&bits[at..at + 4], 2).map(|n| format!("{n:x}")).ok();
            (0..160).step_by(4).map(digit).collect()
        }
        _ => None,
    }
}

/// How long a release rests after it failed, by what failed and by its age.
pub(super) fn rest_for(blame: Blame, published_at: Option<i64>) -> i64 {
    match blame {
        Blame::NoPeers if published_at.is_none_or(|at| at < now() - FRESH_SECS) => NO_PEERS_REST_SECS,
        _ => RETRY_AFTER_SECS,
    }
}

struct Entry {
    guid: String,
    torrent: Option<Torrent>,
    title_id: Option<i64>,
    /// None: for good.
    until: Option<i64>,
}

/// What of the blocklist is in force for a title, except what the file rules put there.
#[derive(Default)]
pub(super) struct Resting {
    entries: Vec<Entry>,
    title_id: Option<i64>,
}

impl Resting {
    /// Why a release is not to be taken now. The same torrent is known at every indexer: by its info hash, or, where one of the
    /// two is not known, by its name within the title.
    pub fn why(&self, guid: &str, link: &str, name: &str) -> Option<String> {
        if self.entries.is_empty() {
            return None;
        }
        let this = Torrent::of(link, name);
        let same = |entry: &&Entry| {
            entry.guid == guid
                || entry.torrent.as_ref().is_some_and(|failed| match (&failed.hash, &this.hash) {
                    (Some(failed), Some(this)) => failed == this,
                    _ => entry.title_id == self.title_id && failed.key == this.key && !this.key.is_empty(),
                })
        };
        // For good counts more than any time.
        let until = self.entries.iter().filter(same).map(|entry| entry.until.unwrap_or(i64::MAX)).max()?;
        if until == i64::MAX {
            return Some("It is on the blocklist after an earlier failure".into());
        }
        let hours = ((until - now()) as f64 / 3600.0).ceil().max(1.0) as i64;
        let wait = match hours {
            1 => "1 hour".to_string(),
            2..48 => format!("{hours} hours"),
            _ => format!("{} days", (hours + 12) / 24),
        };
        Some(format!("{RESTS}, which may not be its fault; it is tried again in {wait}"))
    }
}

/// How many episodes of a season have to fail as incomplete before the other posts of that group come last, and for how long.
const INCOMPLETE_FROM: usize = 2;
const INCOMPLETE_SECS: i64 = 86_400;

impl Indexers {
    /// The groups whose posts of this item's season were incomplete for several episodes within a day. Posts of one family are
    /// made at one time and go at one time, so the others are likely not whole either. Names as in `preferences::same_group`.
    pub(super) fn incomplete_groups(&self, item_id: i64) -> IndexerResult<Vec<String>> {
        let conn = self.db.read()?;
        let mut stmt = conn.prepare_cached(
            "SELECT DISTINCT b.item_id, b.release_title FROM blocklist b JOIN item i ON i.id = b.item_id
               JOIN item this ON this.title_id = i.title_id AND this.season_number IS i.season_number
              WHERE this.id = ?1 AND i.kind = 'episode' AND b.rule_key IS NULL AND b.at > ?2
                AND b.reason LIKE 'the release is incomplete%'",
        )?;
        let failed = stmt
            .query_map(params![item_id, now() - INCOMPLETE_SECS], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut groups: Vec<(String, HashSet<i64>)> = Vec::new();
        for (episode, name) in failed {
            let Some(group) = preferences::group_of(&name, None) else { continue };
            match groups.iter_mut().find(|(known, _)| preferences::same_group(known, &group)) {
                Some((_, episodes)) => _ = episodes.insert(episode),
                None => groups.push((group, HashSet::from([episode]))),
            }
        }
        groups.retain(|(_, episodes)| episodes.len() >= INCOMPLETE_FROM);
        Ok(groups.into_iter().map(|(group, _)| group).collect())
    }

    /// What rests for the releases of an item.
    pub(super) fn resting(&self, item_id: i64) -> IndexerResult<Resting> {
        let conn = self.db.read()?;
        let sql = "SELECT title_id FROM item WHERE id = ?1";
        let title_id: Option<i64> = conn.query_row(sql, [item_id], |r| r.get(0)).optional()?;
        let mut stmt = conn.prepare_cached(
            "SELECT b.guid, b.torrent_key, b.info_hash, i.title_id, b.until
               FROM blocklist b LEFT JOIN item i ON i.id = b.item_id
              WHERE b.rule_key IS NULL AND (b.until IS NULL OR b.until > ?1)",
        )?;
        let entries = stmt
            .query_map([now()], |r| {
                let key: Option<String> = r.get(1)?;
                let hash: Option<String> = r.get(2)?;
                Ok(Entry {
                    guid: r.get(0)?,
                    torrent: key.map(|key| Torrent { hash, key }),
                    title_id: r.get(3)?,
                    until: r.get(4)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(Resting { entries, title_id })
    }

    /// A release of an item may be taken again: its own entry goes, and those of the same torrent from other indexers.
    pub(super) fn forget_failure(
        &self,
        conn: &rusqlite::Connection,
        item_id: Option<i64>,
        guid: &str,
    ) -> IndexerResult<()> {
        conn.execute(
            "DELETE FROM blocklist WHERE rule_key IS NULL AND (guid = ?1 OR torrent_key IN
                (SELECT b.torrent_key FROM blocklist b WHERE b.guid = ?1 AND b.torrent_key IS NOT NULL AND b.item_id IS ?2)
                    AND item_id IS ?2)",
            params![guid, item_id],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_torrent_is_known_by_its_hash_in_both_ways_of_writing() {
        let hex = "00112233445566778899aabbccddeeff00112233";
        assert_eq!(hash_in(&format!("magnet:?xt=urn:btih:{}&dn=x", hex.to_uppercase())).as_deref(), Some(hex));
        // The same twenty bytes, five bits a letter.
        assert_eq!(hash_in("magnet:?xt=urn:btih:AAISEM2EKVTHPCEZVK54ZXPO74ABCIRT").as_deref(), Some(hex));
        assert_eq!(hash_in("http://indexer.test/made-up.torrent"), None);
        assert_eq!(hash_in("magnet:?xt=urn:btih:short"), None);
    }

    #[test]
    fn a_torrent_without_peers_rests_a_week_and_a_fresh_one_half_a_day() {
        assert_eq!(rest_for(Blame::NoPeers, Some(now() - 30 * 86_400)), 7 * 86_400);
        assert_eq!(rest_for(Blame::NoPeers, None), 7 * 86_400);
        assert_eq!(rest_for(Blame::NoPeers, Some(now() - 3600)), RETRY_AFTER_SECS);
        assert_eq!(rest_for(Blame::Moment, Some(1)), RETRY_AFTER_SECS);
    }

    #[test]
    fn two_torrents_of_one_name_are_told_apart_by_their_hashes() {
        let link = |digit: char| format!("magnet:?xt=urn:btih:{}", String::from(digit).repeat(40));
        let failed = Entry {
            guid: "one".into(),
            torrent: Some(Torrent::of(&link('a'), "Made.Up.Show.S01E07.1080p-GRP")),
            title_id: Some(1),
            until: Some(now() + 7 * 86_400),
        };
        let resting = Resting { entries: vec![failed], title_id: Some(1) };
        let why = |link: &str, name: &str| resting.why("two", link, name);
        assert!(why(&link('a'), "Another name").unwrap().ends_with("tried again in 7 days"));
        assert_eq!(why(&link('b'), "Made.Up.Show.S01E07.1080p-GRP"), None);
        assert!(why("http://indexer.test/1", "Made Up Show S01E07 1080p GRP").is_some(), "only the name is known");
        assert_eq!(why("http://indexer.test/1", "Made.Up.Show.S01E08.1080p-GRP"), None);
    }
}
