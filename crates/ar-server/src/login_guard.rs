//! Slows down guessing of passwords: after some wrong sign-ins for one account from one
//! address, further tries are refused for a while, longer each time.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::extract::{ConnectInfo, FromRequestParts};
use axum::http::StatusCode;
use axum::http::request::Parts;

use crate::AppState;
use crate::error::ApiError;

/// Wrong sign-ins that are let through before the first wait.
const FREE_TRIES: u32 = 5;
/// The first wait; each further wrong sign-in doubles it.
const FIRST_WAIT: Duration = Duration::from_secs(30);
const LONGEST_WAIT: Duration = Duration::from_secs(15 * 60);
/// Wrong sign-ins older than this are forgotten.
const FORGET_AFTER: Duration = Duration::from_secs(15 * 60);

/// The resolved client address a request came from (accounting for trusted reverse proxies).
/// `None` when it is not known, as in an in-process test.
pub struct ClientIp(pub Option<IpAddr>);

impl FromRequestParts<AppState> for ClientIp {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Self::Rejection> {
        let peer = parts.extensions.get::<ConnectInfo<SocketAddr>>().map(|info| info.0.ip());
        Ok(Self(crate::access::client_ip(peer, &parts.headers, &state.settings)))
    }
}

/// The direct TCP peer address, before reverse-proxy header resolution.
pub struct PeerIp(pub Option<IpAddr>);

impl<S: Send + Sync> FromRequestParts<S> for PeerIp {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        Ok(Self(parts.extensions.get::<ConnectInfo<SocketAddr>>().map(|info| info.0.ip())))
    }
}

/// Wrong sign-ins for one account from all addresses together before each further one waits. The
/// address may be made up by whoever sends it (`X-Forwarded-For`), so it cannot be the only count.
/// The wait stays short: a stranger must not be able to keep the owner out.
const FREE_TRIES_ALL: u32 = 50;
const WAIT_ALL: Duration = Duration::from_secs(20);

/// What wrong sign-ins are counted by: the address and the user name in lower case.
type Key = (Option<IpAddr>, String);

struct Tries {
    wrong: u32,
    last: Instant,
    refused_until: Option<Instant>,
}

/// Counts wrong sign-ins by address and user name. A reverse proxy makes every request come
/// from one address; the count is then by user name, which still stops guessing.
#[derive(Clone, Default)]
pub struct LoginGuard {
    tries: Arc<Mutex<HashMap<Key, Tries>>>,
}

fn key(ip: Option<IpAddr>, username: &str) -> Key {
    // One household has a whole IPv6 /64: its addresses count as one.
    let ip = ip.map(|ip| match ip.to_canonical() {
        IpAddr::V6(v6) => IpAddr::V6((u128::from(v6) >> 64 << 64).into()),
        v4 => v4,
    });
    (ip, username.trim().to_lowercase())
}

/// The count of one account over all addresses. No user name has a line break.
fn key_all(username: &str) -> Key {
    (None, format!("all\n{}", username.trim().to_lowercase()))
}

impl LoginGuard {
    /// Refuse the sign-in when this account is waiting out wrong tries from this address.
    pub fn check(&self, ip: Option<IpAddr>, username: &str) -> Result<(), ApiError> {
        self.check_at(ip, username, Instant::now())
    }

    fn check_at(&self, ip: Option<IpAddr>, username: &str, now: Instant) -> Result<(), ApiError> {
        let tries = self.tries.lock().unwrap_or_else(|p| p.into_inner());
        let until = |key: &Key| tries.get(key).and_then(|t| t.refused_until).filter(|until| *until > now);
        let Some(until) = until(&key(ip, username)).max(until(&key_all(username))) else {
            return Ok(());
        };
        let seconds = until.duration_since(now).as_secs() + 1;
        let wait =
            if seconds >= 120 { format!("{} minutes", seconds.div_ceil(60)) } else { format!("{seconds} seconds") };
        Err(ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "too_many_tries",
            format!("Too many wrong sign-ins. Try again in {wait}."),
        ))
    }

    /// Note a wrong sign-in.
    pub fn wrong(&self, ip: Option<IpAddr>, username: &str) {
        self.wrong_at(ip, username, Instant::now())
    }

    fn wrong_at(&self, ip: Option<IpAddr>, username: &str, now: Instant) {
        let mut tries = self.tries.lock().unwrap_or_else(|p| p.into_inner());
        // The list cannot grow without end: what is old goes when it gets long.
        if tries.len() > 10_000 {
            tries.retain(|_, t| now.duration_since(t.last) < FORGET_AFTER || t.refused_until.is_some_and(|u| u > now));
        }
        let entry = tries.entry(key(ip, username)).or_insert(Tries { wrong: 0, last: now, refused_until: None });
        if now.duration_since(entry.last) > FORGET_AFTER && entry.refused_until.is_none_or(|until| until <= now) {
            entry.wrong = 0;
        }
        entry.wrong += 1;
        entry.last = now;
        if entry.wrong >= FREE_TRIES {
            let doubled = FIRST_WAIT.saturating_mul(1 << (entry.wrong - FREE_TRIES).min(10));
            entry.refused_until = Some(now + doubled.min(LONGEST_WAIT));
        }
        let all = tries.entry(key_all(username)).or_insert(Tries { wrong: 0, last: now, refused_until: None });
        if now.duration_since(all.last) > FORGET_AFTER {
            all.wrong = 0;
        }
        all.wrong += 1;
        all.last = now;
        if all.wrong >= FREE_TRIES_ALL {
            all.refused_until = Some(now + WAIT_ALL);
        }
    }

    /// A right sign-in ends the count.
    pub fn right(&self, ip: Option<IpAddr>, username: &str) {
        self.tries.lock().unwrap_or_else(|p| p.into_inner()).remove(&key(ip, username));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrong_sign_ins_are_refused_for_longer_and_longer() {
        let guard = LoginGuard::default();
        let ip = Some(IpAddr::from([10, 0, 0, 7]));
        let start = Instant::now();
        // Four wrong tries are let through.
        for _ in 0..4 {
            guard.wrong_at(ip, "Admin", start);
            assert!(guard.check_at(ip, "admin", start).is_ok());
        }
        // The fifth starts a wait of 30 seconds, whatever the case of the name.
        guard.wrong_at(ip, "admin", start);
        let refused = guard.check_at(ip, " ADMIN ", start).unwrap_err();
        assert_eq!(refused.status, StatusCode::TOO_MANY_REQUESTS);
        assert!(
            refused.message.contains("31 seconds") || refused.message.contains("30 seconds"),
            "{}",
            refused.message
        );
        assert!(guard.check_at(ip, "admin", start + Duration::from_secs(31)).is_ok());
        // Another account, and the same account from another address, are not held up.
        assert!(guard.check_at(ip, "sam", start).is_ok());
        assert!(guard.check_at(Some(IpAddr::from([10, 0, 0, 8])), "admin", start).is_ok());
        // Each further wrong try doubles the wait, up to 15 minutes.
        let later = start + Duration::from_secs(31);
        guard.wrong_at(ip, "admin", later);
        assert!(guard.check_at(ip, "admin", later + Duration::from_secs(45)).is_err());
        assert!(guard.check_at(ip, "admin", later + Duration::from_secs(61)).is_ok());
        for _ in 0..20 {
            guard.wrong_at(ip, "admin", later);
        }
        assert!(guard.check_at(ip, "admin", later + Duration::from_secs(14 * 60)).is_err());
        assert!(guard.check_at(ip, "admin", later + Duration::from_secs(15 * 60 + 1)).is_ok());
        // A right sign-in ends it.
        guard.right(ip, "admin");
        assert!(guard.check_at(ip, "admin", later).is_ok());
    }

    #[test]
    fn an_address_made_up_for_each_try_does_not_help() {
        let guard = LoginGuard::default();
        let start = Instant::now();
        for n in 0..50u8 {
            assert!(guard.check_at(Some(IpAddr::from([10, 0, 1, n])), "admin", start).is_ok());
            guard.wrong_at(Some(IpAddr::from([10, 0, 1, n])), "admin", start);
        }
        let fresh = Some(IpAddr::from([10, 0, 2, 1]));
        assert!(guard.check_at(fresh, "admin", start).is_err());
        assert!(guard.check_at(fresh, "sam", start).is_ok());
        // The owner waits seconds, not a quarter of an hour.
        assert!(guard.check_at(fresh, "admin", start + Duration::from_secs(21)).is_ok());
    }

    #[test]
    fn old_wrong_sign_ins_are_forgotten() {
        let guard = LoginGuard::default();
        let start = Instant::now();
        for _ in 0..4 {
            guard.wrong_at(None, "admin", start);
        }
        // A wrong try half an hour later is the first again.
        let later = start + Duration::from_secs(30 * 60);
        guard.wrong_at(None, "admin", later);
        assert!(guard.check_at(None, "admin", later).is_ok());
    }
}
