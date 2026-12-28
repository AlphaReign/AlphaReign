//! Who may see what, and from where: the libraries a user may see and watch, and whether a
//! request comes from outside the home (for the bitrate limit there).

use std::net::{IpAddr, SocketAddr};

use ar_db::rusqlite::OptionalExtension;
use ar_db::{Db, Settings};
use axum::http::HeaderMap;

use crate::auth::User;
use crate::error::{ApiError, ApiResult};

/// The libraries a user may see: None for all of them.
pub fn libraries_of(db: &Db, user: &User) -> ApiResult<Option<Vec<i64>>> {
    if user.is_admin() {
        return Ok(None);
    }
    if let Some(child) = &user.child {
        return child_libraries(db, child).map(Some);
    }
    let conn = db.read()?;
    let all: bool = conn
        .query_row("SELECT all_libraries FROM user WHERE id = ?1", [user.id], |r| r.get::<_, i64>(0))
        .optional()?
        .is_none_or(|v| v != 0);
    if all {
        return Ok(None);
    }
    let mut stmt = conn.prepare("SELECT library_id FROM user_library WHERE user_id = ?1")?;
    let ids = stmt.query_map([user.id], |r| r.get(0))?.collect::<Result<Vec<i64>, _>>()?;
    Ok(Some(ids))
}

/// The libraries of a child's profile: the chosen ones, and never one the account itself does not see.
fn child_libraries(db: &Db, child: &crate::profiles::Child) -> ApiResult<Vec<i64>> {
    let account = crate::auth::user_by_id(db, child.account_id)?.ok_or_else(ApiError::unauthorized)?;
    let of_account = libraries_of(db, &account)?;
    let conn = db.read()?;
    let mut stmt = conn.prepare(
        "SELECT l.id FROM library l WHERE (SELECT all_libraries FROM profile WHERE id = ?1) = 1
            OR EXISTS (SELECT 1 FROM profile_library p WHERE p.profile_id = ?1 AND p.library_id = l.id)",
    )?;
    let mut ids = stmt.query_map([child.profile_id], |r| r.get(0))?.collect::<Result<Vec<i64>, _>>()?;
    if let Some(allowed) = of_account {
        ids.retain(|id| allowed.contains(id));
    }
    Ok(ids)
}

/// The condition a title (`t`) must meet for the person's age: `1` for anybody but a child. A title
/// without a rating is hidden from a child unless the grown-up said otherwise.
pub fn age_sql(user: &User) -> String {
    let Some(child) = &user.child else { return "1".into() };
    let unrated = i64::from(child.show_unrated);
    let rated = child.max_age.map_or("1".into(), |max| format!("d.age <= {max}"));
    format!(
        "coalesce((SELECT CASE WHEN d.age IS NULL THEN {unrated} ELSE {rated} END
                     FROM title_details d WHERE d.title_id = t.id), {unrated})"
    )
}

/// Libraries the user leaves out of "All libraries" and the home (they still open on their own).
pub fn hidden_libraries(db: &Db, user_id: i64) -> ApiResult<Vec<i64>> {
    let conn = db.read()?;
    let mut stmt = conn.prepare("SELECT library_id FROM library_hidden WHERE user_id = ?1")?;
    let ids = stmt.query_map([user_id], |r| r.get(0))?.collect::<Result<Vec<i64>, _>>()?;
    Ok(ids)
}

/// Set the libraries a user leaves out of "All libraries" and the home.
pub fn set_hidden_libraries(db: &Db, user_id: i64, hidden: &[i64]) -> ApiResult<()> {
    let conn = db.write();
    conn.execute("DELETE FROM library_hidden WHERE user_id = ?1", [user_id])?;
    for library in hidden {
        conn.execute(
            "INSERT OR IGNORE INTO library_hidden (user_id, library_id) SELECT ?1, id FROM library WHERE id = ?2",
            ar_db::rusqlite::params![user_id, library],
        )?;
    }
    Ok(())
}

/// Whether a user may see a title (by its library). A user restricted to specific libraries
/// cannot see titles outside those libraries (including unassigned ones).
pub fn may_see_title(db: &Db, user: &User, title_id: i64) -> ApiResult<bool> {
    let row: Option<Option<i64>> = db
        .read()?
        .query_row(&format!("SELECT library_id FROM title t WHERE id = ?1 AND {}", age_sql(user)), [title_id], |r| {
            r.get(0)
        })
        .optional()?;
    let Some(library) = row else { return Ok(false) };
    let Some(allowed) = libraries_of(db, user)? else { return Ok(true) };
    Ok(library.is_some_and(|l| allowed.contains(&l)))
}

/// Why a user may not have a title that is in the catalogue: `library_taken_away` (they do not see its
/// library any more, or it moved to one they do not see), `age_limit` (a child's profile), or
/// `library_deleted` (it is in no library now). None when they may.
pub fn why_not(db: &Db, user: &User, title_id: i64) -> ApiResult<Option<&'static str>> {
    if may_see_title(db, user, title_id)? {
        return Ok(None);
    }
    let library: Option<i64> = db
        .read()?
        .query_row("SELECT library_id FROM title WHERE id = ?1", [title_id], |r| r.get(0))
        .optional()?
        .flatten();
    let Some(library) = library else { return Ok(Some("library_deleted")) };
    let seen = libraries_of(db, user)?.is_none_or(|allowed| allowed.contains(&library));
    Ok(Some(if seen { "age_limit" } else { "library_taken_away" }))
}

/// Whether a user may watch an item (by its title's library).
pub fn may_see_item(db: &Db, user: &User, item_id: i64) -> ApiResult<bool> {
    let title: Option<i64> =
        db.read()?.query_row("SELECT title_id FROM item WHERE id = ?1", [item_id], |r| r.get(0)).optional()?;
    match title {
        Some(t) => may_see_title(db, user, t),
        None => Ok(false),
    }
}

/// Check whether `ip` falls inside a comma/whitespace-separated list of IPs or CIDR blocks.
pub fn matches_ip_list(ip: IpAddr, list: &str) -> bool {
    let ip = ip.to_canonical();
    list.split([',', '\n', ' ', '\t'])
        .map(str::trim)
        .filter(|entry| !entry.is_empty())
        .any(|entry| cidr_contains(entry, ip))
}

fn cidr_contains(spec: &str, ip: IpAddr) -> bool {
    let ip = ip.to_canonical();
    if let Some((addr_str, prefix_str)) = spec.split_once('/') {
        let (Ok(net_ip), Ok(prefix)) = (addr_str.trim().parse::<IpAddr>(), prefix_str.trim().parse::<u32>()) else {
            return false;
        };
        match (net_ip.to_canonical(), ip) {
            (IpAddr::V4(net), IpAddr::V4(cand)) if prefix <= 32 => {
                let mask = if prefix == 0 { 0 } else { u32::MAX << (32 - prefix) };
                (u32::from(net) & mask) == (u32::from(cand) & mask)
            }
            (IpAddr::V6(net), IpAddr::V6(cand)) if prefix <= 128 => {
                let mask = if prefix == 0 { 0 } else { u128::MAX << (128 - prefix) };
                (u128::from(net) & mask) == (u128::from(cand) & mask)
            }
            _ => false,
        }
    } else {
        spec.parse::<IpAddr>().is_ok_and(|parsed| parsed.to_canonical() == ip)
    }
}

/// Parse an address token from `X-Forwarded-For` or `X-Real-IP`, stripping optional quotes,
/// IPv6 brackets, and `:port`.
pub fn parse_forwarded_ip(raw: &str) -> Option<IpAddr> {
    let s = raw.trim().trim_matches('"');
    if s.is_empty() {
        return None;
    }
    if let Ok(ip) = s.parse::<IpAddr>() {
        return Some(ip.to_canonical());
    }
    if let Ok(sock) = s.parse::<SocketAddr>() {
        return Some(sock.ip().to_canonical());
    }
    if let Some(rest) = s.strip_prefix('[')
        && let Some((inside, _)) = rest.split_once(']')
        && let Ok(ip) = inside.parse::<IpAddr>()
    {
        return Some(ip.to_canonical());
    }
    None
}

/// A private, local or link-local address: inside the home (including IPv4-mapped IPv6 `::ffff:x.x.x.x`).
pub fn is_home(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(v4) => {
            v4.is_private()
                || v4.is_loopback()
                || v4.is_link_local()
                || v4.octets()[0] == 100 && (v4.octets()[1] & 0xC0) == 64
        }
        IpAddr::V6(v6) => {
            v6.is_loopback() || (v6.segments()[0] & 0xfe00) == 0xfc00 || (v6.segments()[0] & 0xffc0) == 0xfe80
        }
    }
}

pub fn is_home_for(ip: IpAddr, settings: &Settings) -> bool {
    let ip = ip.to_canonical();
    if is_home(ip) {
        return true;
    }
    let extra = settings.get_text("network.local_networks");
    !extra.trim().is_empty() && matches_ip_list(ip, &extra)
}

fn peer_is_trusted_proxy(peer: IpAddr, trusted_proxies: &str) -> bool {
    let peer = peer.to_canonical();
    if trusted_proxies.trim().is_empty() { is_home(peer) } else { matches_ip_list(peer, trusted_proxies) }
}

fn forwarded_tokens(headers: &HeaderMap) -> Vec<&str> {
    let mut out = Vec::new();
    for value in headers.get_all("x-forwarded-for") {
        if let Ok(text) = value.to_str() {
            for part in text.split(',') {
                let trimmed = part.trim();
                if !trimmed.is_empty() {
                    out.push(trimmed);
                }
            }
        } else {
            out.push("<invalid>");
        }
    }
    out
}

/// Resolve the real client IP behind an optional reverse proxy. Used by `LoginGuard` and rate limiters.
pub fn client_ip(peer: Option<IpAddr>, headers: &HeaderMap, settings: &Settings) -> Option<IpAddr> {
    let peer = peer?.to_canonical();
    let trusted = settings.get_text("network.trusted_proxies");
    if !peer_is_trusted_proxy(peer, &trusted) {
        return Some(peer);
    }
    let tokens = forwarded_tokens(headers);
    if !tokens.is_empty() {
        if trusted.trim().is_empty() {
            return tokens.last().and_then(|t| parse_forwarded_ip(t)).or(Some(peer));
        }
        for tok in tokens.iter().rev() {
            let Some(ip) = parse_forwarded_ip(tok) else { return Some(peer) };
            if !matches_ip_list(ip, &trusted) {
                return Some(ip);
            }
        }
        return tokens.first().and_then(|t| parse_forwarded_ip(t)).or(Some(peer));
    }
    if let Some(real) = headers.get("x-real-ip").and_then(|v| v.to_str().ok()).and_then(parse_forwarded_ip) {
        return Some(real);
    }
    Some(peer)
}

/// Whether a request comes from outside the home. Behind a trusted reverse proxy, the last
/// non-proxy address of `X-Forwarded-For` is checked; malformed forwarded headers fail closed (remote).
pub fn is_remote(peer: Option<IpAddr>, headers: &HeaderMap) -> bool {
    is_remote_with_lists(peer, headers, "", "")
}

pub fn is_remote_for(peer: Option<IpAddr>, headers: &HeaderMap, settings: &Settings) -> bool {
    let trusted = settings.get_text("network.trusted_proxies");
    let local = settings.get_text("network.local_networks");
    is_remote_with_lists(peer, headers, &trusted, &local)
}

fn is_remote_with_lists(
    peer: Option<IpAddr>,
    headers: &HeaderMap,
    trusted_proxies: &str,
    local_networks: &str,
) -> bool {
    let is_local =
        |ip: IpAddr| is_home(ip) || (!local_networks.trim().is_empty() && matches_ip_list(ip, local_networks));
    let Some(peer) = peer.map(|ip| ip.to_canonical()) else { return false };
    let trusted = peer_is_trusted_proxy(peer, trusted_proxies);
    if !trusted {
        return !is_local(peer);
    }
    let tokens = forwarded_tokens(headers);
    if !tokens.is_empty() {
        if trusted_proxies.trim().is_empty() {
            return match tokens.last().and_then(|t| parse_forwarded_ip(t)) {
                Some(ip) => !is_local(ip),
                None => true,
            };
        }
        for tok in tokens.iter().rev() {
            let Some(ip) = parse_forwarded_ip(tok) else { return true };
            if !matches_ip_list(ip, trusted_proxies) {
                return !is_local(ip);
            }
        }
        return match tokens.first().and_then(|t| parse_forwarded_ip(t)) {
            Some(ip) => !is_local(ip),
            None => true,
        };
    }
    if let Some(raw_real) = headers.get("x-real-ip") {
        return match raw_real.to_str().ok().and_then(parse_forwarded_ip) {
            Some(ip) => !is_local(ip),
            None => true,
        };
    }
    // A proxy that says it in another way. What cannot be read counts as from outside.
    if let Some(raw) = headers.get_all("forwarded").iter().next_back() {
        let last = raw.to_str().ok().and_then(|text| text.split(',').next_back());
        let given = last.and_then(|hop| {
            hop.split(';').find_map(|part| {
                let (name, value) = part.trim().split_once('=')?;
                name.eq_ignore_ascii_case("for").then_some(value)
            })
        });
        return !given.and_then(parse_forwarded_ip).is_some_and(is_local);
    }
    if let Some(raw) = headers.get("cf-connecting-ip") {
        return !raw.to_str().ok().and_then(parse_forwarded_ip).is_some_and(is_local);
    }
    !is_local(peer)
}

/// The most bits per second a user may stream now: 0 for no limit.
pub fn stream_limit(db: &Db, settings: &ar_db::Settings, user: &User, remote: bool) -> ApiResult<u64> {
    if !remote {
        return Ok(0);
    }
    let own: Option<i64> = db
        .read()?
        .query_row("SELECT remote_max_mbps FROM user WHERE id = ?1", [user.account_id()], |r| r.get(0))
        .optional()?
        .flatten();
    let mbps = own.unwrap_or_else(|| settings.get_int("streaming.remote_max_mbps")).max(0) as u64;
    Ok(mbps * 1_000_000)
}

/// The library order a person chose (My settings, Libraries), as library ids; empty: the server's.
pub fn library_order(db: &Db, user_id: i64) -> ApiResult<Vec<i64>> {
    let raw: String = db.read()?.query_row("SELECT preferences FROM user WHERE id = ?1", [user_id], |r| r.get(0))?;
    let saved: serde_json::Value = serde_json::from_str(&raw).unwrap_or_default();
    Ok(saved["libraryOrder"].as_array().map(|ids| ids.iter().filter_map(|v| v.as_i64()).collect()).unwrap_or_default())
}

/// Put things in the person's library order: the libraries they placed first, in their order,
/// then the rest as they came (the server's order). `id` gives a thing's library.
pub fn sort_by_library_order<T>(order: &[i64], things: &mut [T], id: impl Fn(&T) -> i64) {
    things.sort_by_key(|t| order.iter().position(|o| *o == id(t)).unwrap_or(usize::MAX));
}

/// Refuse a title in a library the user may not see, as if it did not exist.
pub fn ensure_title(db: &Db, user: &User, title_id: i64) -> ApiResult<()> {
    if may_see_title(db, user, title_id)? { Ok(()) } else { Err(ApiError::not_found("There is no such title.")) }
}

/// Refuse an item in a library the user may not see, as if it did not exist.
pub fn ensure_item(db: &Db, user: &User, item_id: i64) -> ApiResult<()> {
    if may_see_item(db, user, item_id)? { Ok(()) } else { Err(ApiError::not_found("There is no such item.")) }
}

/// Refuse a library the user may not see.
pub fn ensure_library(db: &Db, user: &User, library_id: i64) -> ApiResult<()> {
    match libraries_of(db, user)? {
        Some(allowed) if !allowed.contains(&library_id) => Err(ApiError::not_found("There is no such library.")),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn home_and_outside_addresses() {
        let headers = HeaderMap::new();
        assert!(!is_remote(Some("192.168.1.20".parse().unwrap()), &headers));
        assert!(!is_remote(Some("127.0.0.1".parse().unwrap()), &headers));
        assert!(!is_remote(Some("100.101.1.2".parse().unwrap()), &headers), "a VPN address (100.64/10) is home");
        assert!(is_remote(Some("203.0.113.9".parse().unwrap()), &headers));
        let mut proxied = HeaderMap::new();
        proxied.insert("x-forwarded-for", "192.168.1.5, 198.51.100.7".parse().unwrap());
        assert!(
            is_remote(Some("10.0.0.2".parse().unwrap()), &proxied),
            "a made-up home address in front does not count"
        );
        // Dual-stack IPv4-mapped IPv6 addresses on the home network are home, not remote.
        assert!(!is_remote(Some("::ffff:192.168.1.20".parse().unwrap()), &headers));
        // Multiple X-Forwarded-For headers and malformed entries are handled safely.
        let mut multi = HeaderMap::new();
        multi.append("x-forwarded-for", "192.168.1.5".parse().unwrap());
        multi.append("x-forwarded-for", "198.51.100.7:54321".parse().unwrap());
        assert!(is_remote(Some("127.0.0.1".parse().unwrap()), &multi));
        let mut bad = HeaderMap::new();
        bad.insert("x-forwarded-for", "not-an-ip".parse().unwrap());
        assert!(is_remote(Some("127.0.0.1".parse().unwrap()), &bad), "malformed forwarded IP fails closed");
    }
}
