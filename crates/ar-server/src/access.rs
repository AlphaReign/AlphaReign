//! Who may see what, and from where: the libraries a user may see and watch, and whether a
//! request comes from outside the home (for the bitrate limit there).

use std::net::IpAddr;

use ar_db::Db;
use ar_db::rusqlite::OptionalExtension;
use axum::http::HeaderMap;

use crate::auth::User;
use crate::error::{ApiError, ApiResult};

/// The libraries a user may see: None for all of them.
pub fn libraries_of(db: &Db, user: &User) -> ApiResult<Option<Vec<i64>>> {
    if user.is_admin() {
        return Ok(None);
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

/// Whether a user may see a title (by its library). A title in no library is seen by all.
pub fn may_see_title(db: &Db, user: &User, title_id: i64) -> ApiResult<bool> {
    let Some(allowed) = libraries_of(db, user)? else { return Ok(true) };
    let library: Option<i64> = db
        .read()?
        .query_row("SELECT library_id FROM title WHERE id = ?1", [title_id], |r| r.get(0))
        .optional()?
        .flatten();
    Ok(library.is_none_or(|l| allowed.contains(&l)))
}

/// Whether a user may watch an item (by its title's library).
pub fn may_see_item(db: &Db, user: &User, item_id: i64) -> ApiResult<bool> {
    let title: Option<i64> =
        db.read()?.query_row("SELECT title_id FROM item WHERE id = ?1", [item_id], |r| r.get(0)).optional()?;
    match title {
        Some(t) => may_see_title(db, user, t),
        None => Ok(true),
    }
}

/// A private, local or link-local address: inside the home.
pub fn is_home(ip: IpAddr) -> bool {
    match ip {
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

/// Whether a request comes from outside the home. Behind the owner's reverse proxy (which sits
/// at home) the last address of X-Forwarded-For is the one the proxy saw; earlier ones are
/// written by the viewer and may be made up.
pub fn is_remote(peer: Option<IpAddr>, headers: &HeaderMap) -> bool {
    let Some(peer) = peer else { return false };
    if !is_home(peer) {
        return true;
    }
    let forwarded = headers
        .get("x-forwarded-for")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(',').next_back())
        .and_then(|v| v.trim().parse::<IpAddr>().ok());
    forwarded.is_some_and(|ip| !is_home(ip))
}

/// The most bits per second a user may stream now: 0 for no limit.
pub fn stream_limit(db: &Db, settings: &ar_db::Settings, user: &User, remote: bool) -> ApiResult<u64> {
    if !remote {
        return Ok(0);
    }
    let own: Option<i64> = db
        .read()?
        .query_row("SELECT remote_max_mbps FROM user WHERE id = ?1", [user.id], |r| r.get(0))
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
    }
}
