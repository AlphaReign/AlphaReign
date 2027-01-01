//! Children's profiles under an account. The server keeps which profile a browser or a device is in,
//! so no request can name another one. In a child's profile every call is refused but the few in
//! [`FOR_A_CHILD`], and what it sees is limited to its libraries and its age. Leaving it needs the
//! account's PIN.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ar_db::rusqlite::{Connection, OptionalExtension, params};
use ar_db::{Db, now};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::AppState;
use crate::auth::{self, User};
use crate::error::{ApiError, ApiResult};

/// What a child's profile may call; every other call that needs a sign-in is refused, also one that
/// is added later. Whatever is put here must keep to `access::libraries_of` and `access::age_sql`.
pub const FOR_A_CHILD: &[(&str, &str)] = &[
    ("GET", "/auth/me"),
    ("GET", "/auth/preferences"),
    ("PUT", "/auth/preferences"),
    ("GET", "/avatars/ready"),
    ("GET", "/avatars/{id}"),
    ("GET", "/events"),
    ("GET", "/images/tmdb/{size}/{file}"),
    ("GET", "/libraries"),
    ("GET", "/notices"),
    ("GET", "/titles"),
    ("GET", "/titles/{id}"),
    ("GET", "/titles/{id}/watched"),
    ("PUT", "/titles/{id}/watched"),
    ("POST", "/items/{id}/watched"),
    ("DELETE", "/items/{id}/watched"),
    ("GET", "/play/home"),
    ("GET", "/play/library"),
    ("GET", "/play/library/filters"),
    ("GET", "/play/library/letters"),
    ("GET", "/play/continue"),
    ("GET", "/play/next-up"),
    ("GET", "/play/titles/{id}/play"),
    ("PUT", "/play/titles/{id}/choice"),
    ("GET", "/play/choices"),
    ("GET", "/play/items/{id}/versions"),
    ("GET", "/play/positions/{item_id}"),
    ("PUT", "/play/positions/{item_id}"),
    ("DELETE", "/play/positions/{item_id}"),
    ("GET", "/play/sessions"),
    ("POST", "/play/sessions"),
    ("DELETE", "/play/sessions/{id}"),
    ("POST", "/play/sessions/{id}/progress"),
    ("GET", "/play/history"),
    ("GET", "/play/history/filters"),
    ("GET", "/play/downloads"),
    ("POST", "/play/downloads"),
    ("POST", "/play/downloads/{id}/retry"),
    ("DELETE", "/play/downloads/{id}"),
    ("POST", "/play/downloads/{id}/complete"),
    ("DELETE", "/play/downloads/rules/{id}"),
    ("POST", "/play/offline/sync"),
    ("GET", "/profiles"),
    ("POST", "/profiles/{id}/enter"),
];

const MOST_PROFILES: i64 = 12;
/// The id of the account itself in the list of profiles.
const THE_ACCOUNT: i64 = 0;

/// The limits of a child's profile.
#[derive(Debug, Clone, PartialEq)]
pub struct Child {
    pub profile_id: i64,
    /// The account it is under.
    pub account_id: i64,
    /// Titles rated for someone older are hidden. None: no limit by age.
    pub max_age: Option<i64>,
    pub show_unrated: bool,
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/profiles", get(list).post(create))
        .route("/profiles/pin", put(set_pin))
        .route("/profiles/{id}", put(update).delete(remove))
        .route("/profiles/{id}/enter", post(enter))
}

/// Refuse a call that is not for a child. `path` is the route as it is written in the router.
pub fn guard(user: &User, method: &str, path: Option<&str>) -> ApiResult<()> {
    if user.child.is_none() {
        return Ok(());
    }
    let path = path.and_then(|p| p.strip_prefix("/api/v1")).unwrap_or("");
    let method = if method == "HEAD" { "GET" } else { method };
    if FOR_A_CHILD.contains(&(method, path)) {
        return Ok(());
    }
    Err(ApiError::new(StatusCode::FORBIDDEN, "child_profile", "This is not possible in a child's profile."))
}

/// The person a child's profile watches as.
pub fn child_user(conn: &Connection, profile_id: i64) -> ApiResult<Option<User>> {
    Ok(conn
        .query_row(
            "SELECT person_id, name, user_id, max_age, show_unrated FROM profile
              WHERE id = ?1 AND child = 1 AND person_id IS NOT NULL",
            [profile_id],
            |r| {
                Ok(User {
                    id: r.get(0)?,
                    username: r.get(1)?,
                    display_name: None,
                    role: "user".into(),
                    child: Some(Child {
                        profile_id,
                        account_id: r.get(2)?,
                        max_age: r.get(3)?,
                        show_unrated: r.get(4)?,
                    }),
                })
            },
        )
        .optional()?)
}

/// Somebody active by id: an account, or a child with the limits of its profile.
pub fn person_by_id(db: &Db, id: i64) -> ApiResult<Option<User>> {
    let Some(user) = auth::user_by_id(db, id)? else { return Ok(None) };
    let conn = db.read()?;
    let child: bool =
        conn.query_row("SELECT parent_id IS NOT NULL FROM user WHERE id = ?1", [id], |r| r.get(0)).optional()?
            == Some(true);
    if !child {
        return Ok(Some(user));
    }
    let profile: Option<i64> =
        conn.query_row("SELECT id FROM profile WHERE person_id = ?1 AND child = 1", [id], |r| r.get(0)).optional()?;
    match profile {
        Some(profile) => child_user(&conn, profile),
        None => Ok(None),
    }
}

/// Who acts: the account, or the child whose profile it is in. A profile that cannot be read refuses
/// the call; it never falls back to the account.
pub fn acting(conn: &Connection, account: User, profile_id: Option<i64>) -> ApiResult<Option<User>> {
    match profile_id {
        None => Ok(Some(account)),
        Some(id) => child_user(conn, id),
    }
}

// ----- the PIN ------------------------------------------------------------------------------

const FREE_TRIES: u32 = 5;
const FIRST_WAIT: Duration = Duration::from_secs(60);
const LONGEST_WAIT: Duration = Duration::from_secs(60 * 60);
const FORGET_AFTER: Duration = Duration::from_secs(15 * 60);
const MAX_GUARD_ENTRIES: usize = 10_000;

/// Wrong PINs for each account: after five, each further one waits, twice as long each time.
#[derive(Clone, Default)]
pub struct PinGuard(Arc<Mutex<HashMap<i64, Tries>>>);

/// How many wrong ones, until when the next one waits, and when the last wrong one happened.
#[derive(Clone, Copy)]
struct Tries {
    wrong: u32,
    until: Option<Instant>,
    last: Instant,
}

impl PinGuard {
    fn wait(&self, account: i64) -> Option<Duration> {
        let all = self.0.lock().unwrap_or_else(|p| p.into_inner());
        all.get(&account)?.until?.checked_duration_since(Instant::now()).filter(|d| !d.is_zero())
    }

    /// Count a wrong one. Gives the tries that are left before a wait, and the wait.
    fn wrong(&self, account: i64) -> (u32, Option<Duration>) {
        let now = Instant::now();
        let mut all = self.0.lock().unwrap_or_else(|p| p.into_inner());
        if all.len() >= MAX_GUARD_ENTRIES {
            all.retain(|_, t| now.saturating_duration_since(t.last) < FORGET_AFTER || t.until.is_some_and(|u| u > now));
        }
        let entry = all.entry(account).or_insert(Tries { wrong: 0, until: None, last: now });
        if now.saturating_duration_since(entry.last) >= FORGET_AFTER && entry.until.is_none_or(|u| u <= now) {
            entry.wrong = 0;
            entry.until = None;
        }
        entry.last = now;
        entry.wrong += 1;
        if entry.wrong < FREE_TRIES {
            return (FREE_TRIES - entry.wrong, None);
        }
        let wait = FIRST_WAIT.saturating_mul(1 << (entry.wrong - FREE_TRIES).min(10)).min(LONGEST_WAIT);
        entry.until = Some(now + wait);
        (0, Some(wait))
    }

    fn right(&self, account: i64) {
        self.0.lock().unwrap_or_else(|p| p.into_inner()).remove(&account);
    }
}

fn pin_hash(db: &Db, account: i64) -> ApiResult<Option<String>> {
    Ok(db
        .read()?
        .query_row("SELECT profile_pin_hash FROM user WHERE id = ?1", [account], |r| r.get(0))
        .optional()?
        .flatten())
}

fn wrong_pin(tries_left: u32, wait: Option<Duration>) -> Response {
    let message = match wait {
        Some(wait) => {
            format!("Too many wrong PINs. Try again in {} minutes.", wait.as_secs().div_ceil(60).max(1))
        }
        None => "That PIN is wrong.".to_string(),
    };
    let until = wait.map(|w| now() + w.as_secs() as i64);
    let body = json!({
        "error": {"code": "wrong_pin", "message": message},
        "triesLeft": tries_left,
        "lockedUntil": until,
    });
    (StatusCode::FORBIDDEN, Json(body)).into_response()
}

/// None when the PIN is right, else the answer to give.
async fn check_pin(state: &AppState, account: i64, hash: &str, given: Option<&str>) -> Option<Response> {
    if let Some(wait) = state.pin_guard.wait(account) {
        return Some(wrong_pin(0, Some(wait)));
    }
    let trimmed = given.map(|p| p.trim().to_string()).filter(|p| !p.is_empty());
    // Without one it is a question, not a guess.
    let Some(pin) = trimmed else {
        let error =
            json!({"error": {"code": "pin_needed", "message": "The PIN is needed to leave a child's profile."}});
        return Some((StatusCode::FORBIDDEN, Json(error)).into_response());
    };
    let stored = hash.to_string();
    let ok = tokio::task::spawn_blocking(move || auth::verify_password(&pin, &stored)).await.unwrap_or(false);
    if ok {
        state.pin_guard.right(account);
        return None;
    }
    let (left, wait) = state.pin_guard.wrong(account);
    tracing::warn!(account, tries_left = left, "wrong PIN for the profiles");
    Some(wrong_pin(left, wait))
}

#[derive(Deserialize)]
struct NewPin {
    pin: String,
    /// The PIN until now, or the account's password when it is forgotten.
    current: Option<String>,
    password: Option<String>,
}

/// Set the PIN, or change it. Only from the account itself: a child's profile may not call this.
async fn set_pin(State(state): State<AppState>, user: User, Json(body): Json<NewPin>) -> ApiResult<Response> {
    let pin = body.pin.trim();
    if !(4..=8).contains(&pin.len()) || !pin.bytes().all(|b| b.is_ascii_digit()) {
        return Err(ApiError::bad_request("The PIN must be 4 to 8 digits."));
    }
    if let Some(hash) = pin_hash(&state.db, user.id)? {
        // The password counts as a guess too, or this would be a way around the wait.
        let password: Option<String> =
            state.db.read()?.query_row("SELECT password_hash FROM user WHERE id = ?1", [user.id], |r| r.get(0))?;
        let by_password = match (&body.password, &password) {
            (Some(given), Some(stored)) if state.pin_guard.wait(user.id).is_none() => {
                let (given, stored) = (given.clone(), stored.clone());
                tokio::task::spawn_blocking(move || auth::verify_password(&given, &stored)).await.unwrap_or(false)
            }
            _ => false,
        };
        if by_password {
            state.pin_guard.right(user.id);
        } else if let Some(refused) =
            check_pin(&state, user.id, &hash, body.current.as_deref().or(body.password.as_deref())).await
        {
            return Ok(refused);
        }
    }
    let pin_owned = pin.to_string();
    let hash = tokio::task::spawn_blocking(move || auth::hash_password(&pin_owned))
        .await
        .map_err(|e| ApiError::internal(e.to_string()))??;
    state.db.write().execute("UPDATE user SET profile_pin_hash = ?1 WHERE id = ?2", params![hash, user.id])?;
    tracing::info!(by = %user.username, "the PIN of the profiles was set");
    Ok(Json(json!({"ok": true})).into_response())
}

// ----- the profiles -------------------------------------------------------------------------

fn all(state: &AppState, user: &User) -> ApiResult<Value> {
    let account = user.account_id();
    let current = user.child.as_ref().map_or(THE_ACCOUNT, |c| c.profile_id);
    let conn = state.db.read()?;
    let (name, avatar, has_pin): (String, Option<String>, bool) = conn.query_row(
        "SELECT coalesce(display_name, username), avatar, profile_pin_hash IS NOT NULL FROM user WHERE id = ?1",
        [account],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    let mut profiles = vec![json!({
        "id": THE_ACCOUNT, "name": name, "avatar": crate::avatars::shape(avatar.as_deref()),
        "child": false, "locked": has_pin, "current": current == THE_ACCOUNT,
    })];
    let mut stmt = conn.prepare(
        "SELECT p.id, p.name, u.avatar, p.max_age, p.show_unrated, p.all_libraries,
                (SELECT group_concat(l.library_id) FROM profile_library l WHERE l.profile_id = p.id)
           FROM profile p JOIN user u ON u.id = p.person_id
          WHERE p.user_id = ?1 AND p.child = 1 ORDER BY p.position, p.id",
    )?;
    let rows = stmt.query_map([account], |r| {
        let id: i64 = r.get(0)?;
        let mut profile = json!({
            "id": id, "name": r.get::<_, String>(1)?,
            "avatar": crate::avatars::shape(r.get::<_, Option<String>>(2)?.as_deref()),
            "child": true, "locked": false, "current": current == id,
        });
        // The limits are for the grown-up who sets them.
        if user.child.is_none() {
            profile["maxAge"] = json!(r.get::<_, Option<i64>>(3)?);
            profile["showUnrated"] = json!(r.get::<_, bool>(4)?);
            let libraries: Vec<i64> = r
                .get::<_, Option<String>>(6)?
                .map(|l| l.split(',').filter_map(|x| x.parse().ok()).collect())
                .unwrap_or_default();
            profile["libraries"] = if r.get::<_, bool>(5)? { Value::Null } else { json!(libraries) };
        }
        Ok(profile)
    })?;
    for row in rows {
        profiles.push(row?);
    }
    Ok(json!({"profiles": profiles, "leavePinNeeded": user.child.is_some(), "pinSet": has_pin}))
}

async fn list(State(state): State<AppState>, user: User) -> ApiResult<Json<Value>> {
    Ok(Json(all(&state, &user)?))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProfileBody {
    name: String,
    max_age: Option<i64>,
    #[serde(default)]
    show_unrated: bool,
    /// None: every library the account sees.
    libraries: Option<Vec<i64>>,
    /// A ready-made picture; absent leaves it as it is.
    avatar: Option<String>,
}

impl ProfileBody {
    fn check(&mut self, state: &AppState, user: &User) -> ApiResult<()> {
        self.name = self.name.trim().to_string();
        if self.name.is_empty() || self.name.chars().count() > 40 || self.name.chars().any(char::is_control) {
            return Err(ApiError::bad_request("The name must be 1 to 40 characters."));
        }
        if self.max_age.is_some_and(|age| !(0..=21).contains(&age)) {
            return Err(ApiError::bad_request("The age must be 0 to 21."));
        }
        if let Some(libraries) = &self.libraries {
            if libraries.is_empty() {
                return Err(ApiError::bad_request("Choose at least one library."));
            }
            for id in libraries {
                crate::access::ensure_library(&state.db, user, *id)?;
            }
        }
        if self.avatar.as_deref().is_some_and(|name| !crate::avatars::is_ready(name)) {
            return Err(ApiError::bad_request("There is no such ready-made picture."));
        }
        Ok(())
    }

    fn store_libraries(&self, conn: &Connection, id: i64) -> ApiResult<()> {
        conn.execute("DELETE FROM profile_library WHERE profile_id = ?1", [id])?;
        for library in self.libraries.iter().flatten() {
            conn.execute(
                "INSERT OR IGNORE INTO profile_library (profile_id, library_id) SELECT ?1, id FROM library WHERE id = ?2",
                params![id, library],
            )?;
        }
        Ok(())
    }
}

fn taken(e: ar_db::rusqlite::Error) -> ApiError {
    match e.sqlite_error_code() {
        Some(ar_db::rusqlite::ErrorCode::ConstraintViolation) => {
            ApiError::conflict("There is a profile with that name already.")
        }
        _ => e.into(),
    }
}

async fn create(
    State(state): State<AppState>,
    user: User,
    Json(mut body): Json<ProfileBody>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    body.check(&state, &user)?;
    // Without a PIN a child could step out of it.
    if pin_hash(&state.db, user.id)?.is_none() {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "pin_not_set",
            "Set a PIN first: it is needed to leave a child's profile.",
        ));
    }
    {
        let mut conn = state.db.write();
        let tx = conn.transaction()?;
        let count: i64 = tx.query_row("SELECT count(*) FROM profile WHERE user_id = ?1", [user.id], |r| r.get(0))?;
        if count >= MOST_PROFILES {
            return Err(ApiError::conflict(format!("There can be {MOST_PROFILES} profiles.")));
        }
        // A name nobody can type at a sign-in; the profile's own name is what is shown.
        let hidden = format!("~{}", hex::encode(rand::random::<[u8; 12]>()));
        tx.execute(
            "INSERT INTO user (username, display_name, role, created_at, parent_id, avatar) VALUES (?1, ?2, 'user', ?3, ?4, ?5)",
            params![hidden, body.name, now(), user.id, body.avatar],
        )?;
        let person = tx.last_insert_rowid();
        tx.execute(
            "INSERT INTO profile (user_id, person_id, name, child, max_age, show_unrated, all_libraries, position, created_at)
             VALUES (?1, ?2, ?3, 1, ?4, ?5, ?6, ?7, ?8)",
            params![user.id, person, body.name, body.max_age, body.show_unrated, body.libraries.is_none(), count, now()],
        )
        .map_err(taken)?;
        body.store_libraries(&tx, tx.last_insert_rowid())?;
        tx.commit()?;
    }
    tracing::info!(by = %user.username, name = %body.name, "child's profile made");
    Ok((StatusCode::CREATED, Json(all(&state, &user)?)))
}

/// The hidden person of one of the account's own profiles.
fn person_of(db: &Db, user: &User, id: i64) -> ApiResult<i64> {
    db.read()?
        .query_row(
            "SELECT person_id FROM profile WHERE id = ?1 AND user_id = ?2 AND child = 1 AND person_id IS NOT NULL",
            params![id, user.account_id()],
            |r| r.get(0),
        )
        .optional()?
        .ok_or_else(|| ApiError::not_found("There is no such profile."))
}

/// What a person watches now ends: their limits changed, or they are gone.
fn end_streams(state: &AppState, person: i64) {
    for s in state.streaming.sessions().into_iter().filter(|s| s.user_id == person) {
        state.streaming.end(&s.session_id);
    }
}

async fn update(
    State(state): State<AppState>,
    user: User,
    Path(id): Path<i64>,
    Json(mut body): Json<ProfileBody>,
) -> ApiResult<Json<Value>> {
    let person = person_of(&state.db, &user, id)?;
    body.check(&state, &user)?;
    {
        let mut conn = state.db.write();
        let tx = conn.transaction()?;
        tx.execute(
            "UPDATE profile SET name = ?1, max_age = ?2, show_unrated = ?3, all_libraries = ?4 WHERE id = ?5",
            params![body.name, body.max_age, body.show_unrated, body.libraries.is_none(), id],
        )
        .map_err(taken)?;
        tx.execute(
            "UPDATE user SET display_name = ?1, avatar = coalesce(?2, avatar) WHERE id = ?3",
            params![body.name, body.avatar, person],
        )?;
        body.store_libraries(&tx, id)?;
        tx.commit()?;
    }
    end_streams(&state, person);
    state.publish("users", json!({}));
    Ok(Json(all(&state, &user)?))
}

/// Remove a profile with what it watched. A browser or a device that is in it is signed out: it must
/// not become the grown-up's.
async fn remove(State(state): State<AppState>, user: User, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    let person = person_of(&state.db, &user, id)?;
    end_streams(&state, person);
    {
        let mut conn = state.db.write();
        let tx = conn.transaction()?;
        tx.execute("DELETE FROM session WHERE profile_id = ?1", [id])?;
        tx.execute("DELETE FROM device WHERE profile_id = ?1", [id])?;
        tx.execute("DELETE FROM profile WHERE id = ?1", [id])?;
        tx.execute("DELETE FROM user WHERE id = ?1 AND parent_id IS NOT NULL", [person])?;
        tx.commit()?;
    }
    tracing::info!(by = %user.username, profile = id, "child's profile removed");
    state.publish("users", json!({}));
    Ok(Json(all(&state, &user)?))
}

#[derive(Default, Deserialize)]
struct Enter {
    pin: Option<String>,
}

/// Go into a profile, or back to the account (id 0). To the account the PIN is always asked when
/// there is one, and so it is from one child's profile to another.
async fn enter(
    State(state): State<AppState>,
    user: User,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Json(body): Json<Enter>,
) -> ApiResult<Response> {
    let account = user.account_id();
    if id != THE_ACCOUNT {
        person_of(&state.db, &user, id)?;
    }
    if user.child.as_ref().is_some_and(|c| c.profile_id == id) {
        return Ok(Json(all(&state, &user)?).into_response());
    }
    if (id == THE_ACCOUNT || user.child.is_some())
        && let Some(hash) = pin_hash(&state.db, account)?
        && let Some(refused) = check_pin(&state, account, &hash, body.pin.as_deref()).await
    {
        return Ok(refused);
    }
    let profile = (id != THE_ACCOUNT).then_some(id);
    let token = |t: &str| auth::token_hash(t.trim());
    let bearer =
        headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer "));
    let changed = if let Some(t) = bearer {
        state.db.write().execute(
            "UPDATE device SET profile_id = ?1 WHERE token_hash = ?2 AND user_id = ?3",
            params![profile, token(t), account],
        )?
    } else if let Some(t) = auth::session_token(&CookieJar::from_headers(&headers), &headers) {
        state.db.write().execute(
            "UPDATE session SET profile_id = ?1 WHERE token_hash = ?2 AND user_id = ?3",
            params![profile, token(&t), account],
        )?
    } else {
        0
    };
    if changed == 0 {
        return Err(ApiError::bad_request("Only a browser or an app that is signed in can be in a profile."));
    }
    let conn = state.db.read()?;
    let now_as = match profile {
        Some(id) => child_user(&conn, id)?,
        None => auth::user_by_id(&state.db, account)?,
    }
    .ok_or_else(ApiError::unauthorized)?;
    drop(conn);
    tracing::info!(profile = %now_as.username, "profile chosen");
    Ok(Json(all(&state, &now_as)?).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrong_pins_wait_longer_each_time() {
        let guard = PinGuard::default();
        for left in (1..FREE_TRIES).rev() {
            assert_eq!(guard.wrong(1), (left, None));
        }
        assert_eq!(guard.wrong(1), (0, Some(FIRST_WAIT)));
        assert!(guard.wait(1).is_some() && guard.wait(2).is_none());
        assert_eq!(guard.wrong(1), (0, Some(FIRST_WAIT * 2)));
        for _ in 0..40 {
            guard.wrong(1);
        }
        assert_eq!(guard.wrong(1).1, Some(LONGEST_WAIT));
        guard.right(1);
        assert!(guard.wait(1).is_none());
        assert_eq!(guard.wrong(1).0, FREE_TRIES - 1);
    }
}
