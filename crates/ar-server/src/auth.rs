//! Accounts, passwords, sessions and the request extractors that check them.

use ar_db::rusqlite::{OptionalExtension, params};
use ar_db::{Db, now};
use argon2::{Argon2, PasswordHasher, PasswordVerifier};
use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use axum_extra::extract::CookieJar;
use axum_extra::extract::cookie::{Cookie, SameSite};
use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::AppState;
use crate::error::{ApiError, ApiResult};

pub const SESSION_COOKIE: &str = "alphareign_session";
/// The same over https. It has a name of its own because a browser keeps cookies by host, whatever
/// the port: after a sign-in at https://nas it would refuse the plain one of http://nas:8282.
pub const SECURE_SESSION_COOKIE: &str = "alphareign_session_s";

/// The session a browser sent: over https that of https, else the plain one.
pub fn session_token(jar: &CookieJar, headers: &axum::http::HeaderMap) -> Option<String> {
    let names = if is_https(headers) {
        [SECURE_SESSION_COOKIE, SESSION_COOKIE]
    } else {
        [SESSION_COOKIE, SECURE_SESSION_COOKIE]
    };
    names.iter().find_map(|name| jar.get(name)).map(|cookie| cookie.value().to_string())
}

#[derive(Debug, Clone, Serialize)]
pub struct User {
    pub id: i64,
    pub username: String,
    #[serde(rename = "displayName")]
    pub display_name: Option<String>,
    pub role: String,
    /// Set when a child's profile acts, not the account itself: then `id` is the child's own.
    #[serde(skip)]
    pub child: Option<crate::profiles::Child>,
}

impl User {
    /// The account that signed in.
    pub fn account_id(&self) -> i64 {
        self.child.as_ref().map_or(self.id, |c| c.account_id)
    }

    pub fn is_admin(&self) -> bool {
        self.role == "admin"
    }
}

pub fn hash_password(password: &str) -> ApiResult<String> {
    Argon2::default().hash_password(password.as_bytes()).map(|h| h.to_string()).map_err(|e| {
        tracing::error!(error = %e, "could not hash a password");
        ApiError::new(axum::http::StatusCode::INTERNAL_SERVER_ERROR, "internal", "Could not store the password.")
    })
}

pub fn verify_password(password: &str, stored: &str) -> bool {
    Argon2::default().verify_password(password.as_bytes(), stored).is_ok()
}

/// 32 random bytes as hex. Used for session tokens and API keys.
pub fn random_token() -> String {
    hex::encode(rand::random::<[u8; 32]>())
}

pub fn token_hash(token: &str) -> String {
    hex::encode(Sha256::digest(token.as_bytes()))
}

/// Compare two strings without stopping at the first difference.
pub fn constant_time_eq(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Whether the caller reached AlphaReign over HTTPS (via a reverse proxy's `X-Forwarded-Proto`
/// or `Forwarded` header).
pub fn is_https(headers: &axum::http::HeaderMap) -> bool {
    if let Some(proto) = headers.get("x-forwarded-proto").and_then(|v| v.to_str().ok())
        && proto.split(',').next().is_some_and(|first| first.trim().eq_ignore_ascii_case("https"))
    {
        return true;
    }
    headers
        .get("forwarded")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|f| f.split([';', ',']).any(|part| part.trim().eq_ignore_ascii_case("proto=https")))
}

/// Atomically create the first admin account only when the `user` table is empty.
pub fn create_initial_admin(db: &Db, username: &str, password: &str) -> ApiResult<User> {
    let username = username.trim();
    if username.len() < 2 || username.len() > 64 {
        return Err(ApiError::bad_request("The user name must be 2 to 64 characters."));
    }
    if password.chars().count() < 10 {
        return Err(ApiError::bad_request("The password must be at least 10 characters."));
    }
    // Asked first without the lock: hashing is slow on purpose, and anyone may call this.
    if user_count(db)? > 0 {
        return Err(ApiError::conflict("AlphaReign is already set up."));
    }
    let hash = hash_password(password)?;
    let conn = db.write();
    let count: i64 = conn.query_row("SELECT count(*) FROM user", [], |r| r.get(0))?;
    if count > 0 {
        return Err(ApiError::conflict("AlphaReign is already set up."));
    }
    conn.execute(
        "INSERT INTO user (username, password_hash, role, created_at) VALUES (?1, ?2, 'admin', ?3)",
        params![username, hash, now()],
    )?;
    Ok(User {
        id: conn.last_insert_rowid(),
        username: username.to_string(),
        display_name: None,
        role: "admin".to_string(),
        child: None,
    })
}

pub fn user_count(db: &Db) -> ApiResult<i64> {
    Ok(db.read()?.query_row("SELECT count(*) FROM user", [], |r| r.get(0))?)
}

pub fn create_user(db: &Db, username: &str, password: &str, role: &str) -> ApiResult<User> {
    let username = username.trim();
    if username.len() < 2 || username.len() > 64 {
        return Err(ApiError::bad_request("The user name must be 2 to 64 characters."));
    }
    if password.chars().count() < 10 {
        return Err(ApiError::bad_request("The password must be at least 10 characters."));
    }
    let hash = hash_password(password)?;
    let conn = db.write();
    let inserted = conn.execute(
        "INSERT INTO user (username, password_hash, role, created_at) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(username) DO NOTHING",
        params![username, hash, role, now()],
    )?;
    if inserted == 0 {
        return Err(ApiError::conflict("That user name is already taken."));
    }
    Ok(User {
        id: conn.last_insert_rowid(),
        username: username.to_string(),
        display_name: None,
        role: role.to_string(),
        child: None,
    })
}

/// Check a user name and password. The same answer is given for an unknown
/// user and a wrong password.
pub fn check_login(db: &Db, username: &str, password: &str) -> ApiResult<Option<User>> {
    let row = db
        .read()?
        .query_row(
            "SELECT id, username, display_name, role, password_hash FROM user WHERE username = ?1 AND disabled = 0",
            [username.trim()],
            |r| Ok((account(r)?, r.get::<_, Option<String>>(4)?)),
        )
        .optional()?;
    match row {
        Some((user, Some(hash))) if verify_password(password, &hash) => Ok(Some(user)),
        Some(_) => Ok(None),
        None => {
            // Spend the same time as a real check so timing does not reveal which names exist.
            let _ = hash_password(password);
            Ok(None)
        }
    }
}

pub fn start_session(state: &AppState, user: &User, headers: &axum::http::HeaderMap) -> ApiResult<Cookie<'static>> {
    let user_agent = headers.get("user-agent").and_then(|v| v.to_str().ok());
    let token = random_token();
    let days = state.settings.get_int("auth.session_days").max(1);
    let t = now();
    state.db.write().execute(
        "INSERT INTO session (token_hash, user_id, created_at, expires_at, user_agent) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![token_hash(&token), user.id, t, t + days * 86_400, user_agent],
    )?;
    state.db.write().execute("UPDATE user SET last_seen_at = ?1 WHERE id = ?2", params![t, user.id])?;
    let name = if is_https(headers) { SECURE_SESSION_COOKIE } else { SESSION_COOKIE };
    let mut cookie = Cookie::new(name, token);
    cookie.set_http_only(true);
    cookie.set_same_site(SameSite::Strict);
    cookie.set_path("/");
    cookie.set_max_age(time_duration(days));
    if is_https(headers) {
        cookie.set_secure(true);
    }
    Ok(cookie)
}

fn time_duration(days: i64) -> time::Duration {
    time::Duration::days(days)
}

pub fn end_session(db: &Db, token: &str) -> ApiResult<()> {
    db.write().execute("DELETE FROM session WHERE token_hash = ?1", [token_hash(token)])?;
    Ok(())
}

pub fn expired_cookie_for(headers: &axum::http::HeaderMap) -> Cookie<'static> {
    let name = if is_https(headers) { SECURE_SESSION_COOKIE } else { SESSION_COOKIE };
    let mut cookie = Cookie::new(name, "");
    cookie.set_path("/");
    cookie.set_http_only(true);
    cookie.set_same_site(SameSite::Strict);
    cookie.set_max_age(time_duration(0));
    if is_https(headers) {
        cookie.set_secure(true);
    }
    cookie
}

/// Remove sessions past their expiry. Returns how many were removed.
pub fn prune_sessions(db: &Db) -> ApiResult<usize> {
    Ok(db.write().execute("DELETE FROM session WHERE expires_at < ?1", [now()])?)
}

pub fn user_for_session(db: &Db, token: &str) -> ApiResult<Option<User>> {
    let conn = db.read()?;
    let found: Option<(User, Option<i64>)> = conn
        .query_row(
            "SELECT u.id, u.username, u.display_name, u.role, s.profile_id
             FROM session s JOIN user u ON u.id = s.user_id
             WHERE s.token_hash = ?1 AND s.expires_at > ?2 AND u.disabled = 0",
            params![token_hash(token), now()],
            |r| Ok((account(r)?, r.get(4)?)),
        )
        .optional()?;
    match found {
        Some((user, profile)) => crate::profiles::acting(&conn, user, profile),
        None => Ok(None),
    }
}

/// An account from a row that begins with id, username, display_name, role.
fn account(r: &ar_db::rusqlite::Row<'_>) -> ar_db::rusqlite::Result<User> {
    Ok(User { id: r.get(0)?, username: r.get(1)?, display_name: r.get(2)?, role: r.get(3)?, child: None })
}

/// An active user by id.
pub fn user_by_id(db: &Db, id: i64) -> ApiResult<Option<User>> {
    Ok(db
        .read()?
        .query_row(
            "SELECT id, username, display_name, role FROM user WHERE id = ?1 AND disabled = 0
                AND NOT EXISTS (SELECT 1 FROM user p WHERE p.id = user.parent_id AND p.disabled = 1)",
            [id],
            account,
        )
        .optional()?)
}

fn first_admin(db: &Db) -> ApiResult<Option<User>> {
    Ok(db
        .read()?
        .query_row(
            "SELECT id, username, display_name, role FROM user WHERE role = 'admin' AND disabled = 0 ORDER BY id LIMIT 1",
            [],
            account,
        )
        .optional()?)
}

/// Any signed-in user. Accepts the session cookie, or the API key in `X-Api-Key`
/// (which acts as the first admin), or a device token
/// (`Authorization: Bearer`) from a native app.
impl FromRequestParts<AppState> for User {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Self::Rejection> {
        let user = who(parts, state)?;
        // Here, where every call that needs a sign-in passes, so that none can be forgotten.
        let route = parts.extensions.get::<axum::extract::MatchedPath>().map(|p| p.as_str());
        crate::profiles::guard(&user, parts.method.as_str(), route)?;
        Ok(user)
    }
}

fn who(parts: &Parts, state: &AppState) -> ApiResult<User> {
    if let Some(given) = parts.headers.get("x-api-key").and_then(|v| v.to_str().ok()) {
        let key = state.settings.get_text("general.api_key");
        if !key.is_empty() && constant_time_eq(given, &key) {
            return first_admin(&state.db)?.ok_or_else(ApiError::unauthorized);
        }
        return Err(ApiError::unauthorized());
    }
    if let Some(token) = parts
        .headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
    {
        return crate::devices::user_for_device(&state.db, token.trim())?.ok_or_else(ApiError::unauthorized);
    }
    let jar = CookieJar::from_headers(&parts.headers);
    let token = session_token(&jar, &parts.headers).ok_or_else(ApiError::unauthorized)?;
    user_for_session(&state.db, &token)?.ok_or_else(ApiError::unauthorized)
}

/// A signed-in admin.
pub struct Admin(pub User);

impl FromRequestParts<AppState> for Admin {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Self::Rejection> {
        let user = User::from_request_parts(parts, state).await?;
        if user.is_admin() { Ok(Admin(user)) } else { Err(ApiError::forbidden()) }
    }
}

/// Optional signed-in user (never rejects when unauthenticated).
pub struct OptionalUser(pub Option<User>);

impl FromRequestParts<AppState> for OptionalUser {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Self::Rejection> {
        Ok(OptionalUser(User::from_request_parts(parts, state).await.ok()))
    }
}
