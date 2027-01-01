//! The people of the household: the admin makes, changes and removes accounts, and each
//! person changes their own password.

use ar_db::now;
use ar_db::rusqlite::{OptionalExtension, params};
use ar_mediaservers::ServerIdentity;
use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::routing::{get, post, put};
use axum::{Json, Router};
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::AppState;
use crate::auth::{self, Admin, User};
use crate::error::{ApiError, ApiResult};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/users", get(list).post(create))
        .route("/users/{id}", put(update).delete(remove))
        .route("/auth/password", put(change_password))
        .route("/auth/providers", get(providers))
        .route("/auth/jellyfin", post(jellyfin_sign_in))
        .route("/auth/plex", post(plex_start))
        .route("/auth/plex/{ticket}", get(plex_finish))
        .route("/auth/links", get(my_links))
        .route("/auth/links/jellyfin", post(link_jellyfin))
        .route("/auth/links/plex", post(link_plex_start))
        .route("/auth/links/plex/{ticket}", post(link_plex))
        .route("/auth/links/{server}", axum::routing::delete(unlink))
        .route("/auth/library-view", put(set_library_view))
}

fn all_users(state: &AppState) -> ApiResult<Vec<Value>> {
    let conn = state.db.read()?;
    let mut stmt = conn.prepare(
        "SELECT u.id, u.username, u.display_name, u.role, u.disabled, u.title_limit, u.created_at, u.last_seen_at,
                u.password_hash IS NOT NULL,
                (SELECT count(DISTINCT r.title_id) FROM request r WHERE r.user_id = u.id AND r.state = 'active'),
                (SELECT group_concat(m.name || ' (' || coalesce(a.server_username, 'linked') || ')', ', ')
                   FROM linked_account a JOIN media_server m ON m.id = a.media_server_id WHERE a.user_id = u.id),
                u.all_libraries, u.remote_max_mbps,
                (SELECT group_concat(ul.library_id) FROM user_library ul WHERE ul.user_id = u.id),
                (SELECT group_concat(h.library_id) FROM library_hidden h WHERE h.user_id = u.id),
                u.avatar
         FROM user u WHERE u.parent_id IS NULL ORDER BY u.role = 'admin' DESC, u.username COLLATE NOCASE",
    )?;
    let rows = stmt
        .query_map([], |r| {
            Ok(json!({
                "id": r.get::<_, i64>(0)?,
                "username": r.get::<_, String>(1)?,
                "avatar": crate::avatars::shape(r.get::<_, Option<String>>(15)?.as_deref()),
                "displayName": r.get::<_, Option<String>>(2)?,
                "role": r.get::<_, String>(3)?,
                "disabled": r.get::<_, bool>(4)?,
                "titleLimit": r.get::<_, Option<i64>>(5)?,
                "createdAt": r.get::<_, i64>(6)?,
                "lastSeenAt": r.get::<_, Option<i64>>(7)?,
                "hasPassword": r.get::<_, bool>(8)?,
                "activeTitles": r.get::<_, i64>(9)?,
                "linkedAccounts": r.get::<_, Option<String>>(10)?,
                "allLibraries": r.get::<_, bool>(11)?,
                "remoteMaxMbps": r.get::<_, Option<i64>>(12)?,
                "libraries": r.get::<_, Option<String>>(13)?.map(|l| l.split(',').filter_map(|x| x.parse::<i64>().ok()).collect::<Vec<_>>()).unwrap_or_default(),
                "hiddenLibraries": r.get::<_, Option<String>>(14)?.map(|l| l.split(',').filter_map(|x| x.parse::<i64>().ok()).collect::<Vec<_>>()).unwrap_or_default(),
            }))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

/// The hidden people of the profiles under an account.
fn children_of(state: &AppState, id: i64) -> ApiResult<Vec<i64>> {
    let conn = state.db.read()?;
    let mut stmt = conn.prepare("SELECT id FROM user WHERE parent_id = ?1")?;
    Ok(stmt.query_map([id], |r| r.get(0))?.collect::<Result<_, _>>()?)
}

async fn list(State(state): State<AppState>, _admin: Admin) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"users": all_users(&state)?})))
}

#[derive(Deserialize)]
struct NewUser {
    username: String,
    password: String,
    #[serde(default)]
    role: Option<String>,
}

fn check_role(role: &str) -> ApiResult<()> {
    if matches!(role, "admin" | "user") { Ok(()) } else { Err(ApiError::bad_request("The role is admin or user.")) }
}

async fn create(
    State(state): State<AppState>,
    Admin(admin): Admin,
    Json(body): Json<NewUser>,
) -> ApiResult<Json<Value>> {
    let role = body.role.as_deref().unwrap_or("user");
    check_role(role)?;
    let user = auth::create_user(&state.db, &body.username, &body.password, role)?;
    tracing::info!(user = %user.username, role, by = %admin.username, "user account made");
    state.publish("users", json!({"id": user.id}));
    Ok(Json(json!({"users": all_users(&state)?})))
}

/// How many admins could still sign in if `without` were gone or switched off.
fn other_admins(state: &AppState, without: i64) -> ApiResult<i64> {
    Ok(state.db.read()?.query_row(
        "SELECT count(*) FROM user WHERE role = 'admin' AND disabled = 0 AND id != ?1",
        [without],
        |r| r.get(0),
    )?)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UserChange {
    role: Option<String>,
    disabled: Option<bool>,
    /// A new password. Empty or absent leaves the password as it is.
    password: Option<String>,
    /// The user's own limit of titles in progress. 0 or less goes back to the limit for everyone.
    title_limit: Option<i64>,
    /// The libraries the user may see: null or absent leaves them; an empty list with
    /// `allLibraries` false shows none.
    libraries: Option<Vec<i64>>,
    all_libraries: Option<bool>,
    /// Libraries left out of "All libraries" and the home for this user (they still open).
    hidden_libraries: Option<Vec<i64>>,
    /// Most Mb/s outside the home: 0 no limit, below 0 follows the setting.
    remote_max_mbps: Option<i64>,
}

async fn update(
    State(state): State<AppState>,
    Admin(admin): Admin,
    Path(id): Path<i64>,
    Json(body): Json<UserChange>,
) -> ApiResult<Json<Value>> {
    let current: Option<(String, bool)> = state
        .db
        .read()?
        .query_row("SELECT role, disabled FROM user WHERE id = ?1 AND parent_id IS NULL", [id], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .optional()?;
    let Some((role, disabled)) = current else { return Err(ApiError::not_found("The user was not found.")) };
    let new_role = body.role.clone().unwrap_or_else(|| role.clone());
    check_role(&new_role)?;
    let new_disabled = body.disabled.unwrap_or(disabled);
    // AlphaReign must always have an admin who can sign in.
    if (new_role != "admin" || new_disabled) && other_admins(&state, id)? == 0 {
        return Err(ApiError::conflict("This is the only admin. Make another admin first."));
    }
    state
        .db
        .write()
        .execute("UPDATE user SET role = ?1, disabled = ?2 WHERE id = ?3", params![new_role, new_disabled, id])?;
    if let Some(limit) = body.title_limit {
        state.db.write().execute(
            "UPDATE user SET title_limit = ?1 WHERE id = ?2",
            params![(limit > 0).then_some(limit.min(100_000)), id],
        )?;
    }
    if let Some(password) = body.password.as_deref().filter(|p| !p.is_empty()) {
        set_password(&state, id, password, None).await?;
    }
    if let Some(all) = body.all_libraries {
        state.db.write().execute("UPDATE user SET all_libraries = ?1 WHERE id = ?2", params![all, id])?;
    }
    if let Some(libraries) = &body.libraries {
        let db = state.db.write();
        db.execute("DELETE FROM user_library WHERE user_id = ?1", [id])?;
        for library in libraries {
            db.execute(
                "INSERT OR IGNORE INTO user_library (user_id, library_id) SELECT ?1, id FROM library WHERE id = ?2",
                params![id, library],
            )?;
        }
    }
    if let Some(hidden) = &body.hidden_libraries {
        crate::access::set_hidden_libraries(&state.db, id, hidden)?;
    }
    if let Some(mbps) = body.remote_max_mbps {
        state.db.write().execute(
            "UPDATE user SET remote_max_mbps = ?1 WHERE id = ?2",
            params![(mbps >= 0).then_some(mbps.min(1000)), id],
        )?;
    }
    if new_disabled {
        // A user who is switched off is signed out everywhere (browsers and native devices).
        let conn = state.db.write();
        conn.execute("DELETE FROM session WHERE user_id = ?1", [id])?;
        conn.execute("DELETE FROM device WHERE user_id = ?1", [id])?;
    }
    // A stream of something the user may no longer see, or of a user switched off, ends now and not
    // when the viewer stops. So does a request for a title they may no longer see.
    if new_disabled || new_role != role || body.libraries.is_some() || body.all_libraries.is_some() {
        let user = crate::auth::user_by_id(&state.db, id)?;
        let children = children_of(&state, id)?;
        for s in state.streaming.sessions().into_iter().filter(|s| s.user_id == id || children.contains(&s.user_id)) {
            let keep = match &user {
                Some(user) => crate::access::may_see_item(&state.db, user, s.item_id)?,
                None => false,
            };
            if !keep {
                state.streaming.end(&s.session_id);
                tracing::info!(user = id, session = %s.session_id, "a stream ended: the user may no longer watch it");
            }
        }
        let open_requests: Vec<(i64, i64)> = {
            let conn = state.db.read()?;
            let mut stmt =
                conn.prepare("SELECT id, title_id FROM request WHERE user_id = ?1 AND state IN ('active', 'pending')")?;
            stmt.query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?
        };
        let mut cancelled_any = false;
        for (req_id, title_id) in open_requests {
            // Someone who is switched off keeps their requests: they may be switched on again.
            let keep = match &user {
                Some(user) => crate::access::may_see_title(&state.db, user, title_id)?,
                None => true,
            };
            if !keep {
                state.lifecycle.cancel_request(id, true, req_id)?;
                cancelled_any = true;
            }
        }
        if cancelled_any {
            state.publish("requests", json!({}));
            state.publish("titles", json!({}));
        }
    }
    tracing::info!(user = id, by = %admin.username, "user account changed");
    state.publish("users", json!({"id": id}));
    Ok(Json(json!({"users": all_users(&state)?})))
}

async fn set_password(
    state: &AppState,
    user_id: i64,
    password: &str,
    keep_session_hash: Option<&str>,
) -> ApiResult<()> {
    if password.chars().count() < 10 {
        return Err(ApiError::bad_request("The password must be at least 10 characters."));
    }
    let owned = password.to_string();
    let hash = tokio::task::spawn_blocking(move || auth::hash_password(&owned))
        .await
        .map_err(|e| ApiError::internal(e.to_string()))??;
    sign_out_others(state, user_id, &hash, keep_session_hash)?;
    crate::devices::forget_signed_out(state)
}

/// Store the new password; whoever was signed in with the old one is signed out, except the one that is kept.
fn sign_out_others(state: &AppState, user_id: i64, hash: &str, keep_session_hash: Option<&str>) -> ApiResult<()> {
    let conn = state.db.write();
    conn.execute("UPDATE user SET password_hash = ?1 WHERE id = ?2", params![hash, user_id])?;
    match keep_session_hash {
        Some(keep) => {
            conn.execute("DELETE FROM session WHERE user_id = ?1 AND token_hash != ?2", params![user_id, keep])?;
        }
        None => {
            conn.execute("DELETE FROM session WHERE user_id = ?1", [user_id])?;
        }
    }
    // The app that changes the password stays signed in, as the browser does.
    conn.execute(
        "DELETE FROM device WHERE user_id = ?1 AND token_hash != ?2",
        params![user_id, keep_session_hash.unwrap_or_default()],
    )?;
    Ok(())
}

async fn remove(State(state): State<AppState>, Admin(admin): Admin, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    if id == admin.id {
        return Err(ApiError::conflict("You cannot remove your own account."));
    }
    if other_admins(&state, id)? == 0 {
        return Err(ApiError::conflict("This is the only admin. Make another admin first."));
    }
    let children = children_of(&state, id)?;
    for s in state.streaming.sessions().into_iter().filter(|s| s.user_id == id || children.contains(&s.user_id)) {
        state.streaming.end(&s.session_id);
    }
    // The person's open requests end, so what only they asked for is no longer kept for them.
    let requests: Vec<i64> = {
        let conn = state.db.read()?;
        let mut stmt = conn.prepare("SELECT id FROM request WHERE user_id = ?1 AND state IN ('active', 'pending')")?;
        stmt.query_map([id], |r| r.get(0))?.collect::<Result<_, _>>()?
    };
    for request in requests {
        state.lifecycle.cancel_request(id, true, request)?;
    }
    let removed = state.db.write().execute("DELETE FROM user WHERE id = ?1 AND parent_id IS NULL", [id])?;
    if removed == 0 {
        return Err(ApiError::not_found("The user was not found."));
    }
    tracing::info!(user = id, by = %admin.username, "user account removed");
    for kind in ["users", "requests", "titles"] {
        state.publish(kind, json!({}));
    }
    Ok(Json(json!({"users": all_users(&state)?})))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PasswordChange {
    #[serde(default)]
    current: String,
    new: String,
}

/// Change your own password. An account that signs in through a media server has none yet
/// and may set one without giving the old one.
async fn change_password(
    State(state): State<AppState>,
    user: User,
    crate::login_guard::ClientIp(ip): crate::login_guard::ClientIp,
    headers: axum::http::HeaderMap,
    jar: CookieJar,
    Json(body): Json<PasswordChange>,
) -> ApiResult<Json<Value>> {
    let counted = format!("password:{}", user.username);
    state.login_guard.check(ip, &counted)?;
    let hash: Option<String> =
        state.db.read()?.query_row("SELECT password_hash FROM user WHERE id = ?1", [user.id], |r| r.get(0))?;
    if let Some(hash) = hash {
        let current = body.current.clone();
        let ok = tokio::task::spawn_blocking(move || auth::verify_password(&current, &hash)).await.unwrap_or(false);
        if !ok {
            state.login_guard.wrong(ip, &counted);
            tokio::time::sleep(std::time::Duration::from_millis(750)).await;
            return Err(ApiError::bad_request("The current password is wrong."));
        }
        state.login_guard.right(ip, &counted);
    }
    let bearer = headers.get("authorization").and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer "));
    let current_hash = bearer
        .map(str::to_string)
        .or_else(|| auth::session_token(&jar, &headers))
        .map(|token| auth::token_hash(&token));
    set_password(&state, user.id, &body.new, current_hash.as_deref()).await?;
    tracing::info!(user = %user.username, at = now(), "password changed");
    Ok(Json(json!({"ok": true})))
}

// ----- signing in with a media server account ------------------------------------

fn sign_in_allowed(state: &AppState) -> ApiResult<()> {
    if state.settings.get_bool("auth.media_server_sign_in") {
        Ok(())
    } else {
        Err(ApiError::not_found("Signing in with a media server is switched off."))
    }
}

/// The media servers a person can sign in with. Shown on the sign-in page, so no account is needed
/// to read it, and it tells only the names.
async fn providers(State(state): State<AppState>) -> ApiResult<Json<Value>> {
    let list: Vec<Value> = if state.settings.get_bool("auth.media_server_sign_in") {
        state
            .media_servers
            .list()?
            .into_iter()
            .filter(|server| server.enabled)
            .map(|server| json!({"id": server.id, "kind": server.kind, "name": server.name}))
            .collect()
    } else {
        Vec::new()
    };
    Ok(Json(json!({"providers": list})))
}

/// A user name nobody has yet, as close to `wanted` as can be.
fn free_username(state: &AppState, wanted: &str) -> ApiResult<String> {
    let base: String = wanted.trim().chars().take(56).collect();
    let base = if base.chars().count() < 2 { "user".to_string() } else { base };
    for n in 1..1000 {
        let candidate = if n == 1 { base.clone() } else { format!("{base} {n}") };
        let taken: i64 = state.db.read()?.query_row(
            "SELECT count(*) FROM user WHERE username = ?1 COLLATE NOCASE",
            [&candidate],
            |r| r.get(0),
        )?;
        if taken == 0 {
            return Ok(candidate);
        }
    }
    Err(ApiError::conflict("No free user name was found."))
}

/// The AlphaReign user for people who proved who they are on a media server: the one their account
/// is linked to, or a new user. All identities are of one person; each is linked to the user.
fn user_for_identities(state: &AppState, identities: &[ServerIdentity]) -> ApiResult<User> {
    let Some(first) = identities.first() else {
        return Err(ApiError::new(
            axum::http::StatusCode::FORBIDDEN,
            "no_access",
            "That account has no access to a media server AlphaReign knows. Ask the admin to share a library with you.",
        ));
    };
    let mut user_id = None;
    for identity in identities {
        if let Some(id) = state.media_servers.user_of(identity)? {
            user_id = Some(id);
            break;
        }
    }
    // The owner of a Plex server is the person the admin linked as its owner in Settings.
    if user_id.is_none() {
        for identity in identities.iter().filter(|identity| identity.owner) {
            if let Some(id) = state.media_servers.owner_user(identity.media_server_id)? {
                user_id = Some(id);
                break;
            }
        }
    }
    let user_id = match user_id {
        Some(id) => id,
        None => {
            let username = free_username(state, &first.username)?;
            let conn = state.db.write();
            conn.execute(
                "INSERT INTO user (username, display_name, role, created_at) VALUES (?1, ?2, 'user', ?3)",
                params![username, first.username, now()],
            )?;
            let id = conn.last_insert_rowid();
            tracing::info!(user = %username, "user account made at the first sign-in with a media server");
            id
        }
    };
    let found: Option<(User, bool)> = state
        .db
        .read()?
        .query_row("SELECT id, username, display_name, role, disabled FROM user WHERE id = ?1", [user_id], |r| {
            Ok((
                User { id: r.get(0)?, username: r.get(1)?, display_name: r.get(2)?, role: r.get(3)?, child: None },
                r.get(4)?,
            ))
        })
        .optional()?;
    let Some((user, disabled)) = found else { return Err(ApiError::unauthorized()) };
    if disabled {
        return Err(ApiError::new(
            axum::http::StatusCode::FORBIDDEN,
            "disabled",
            "This account is switched off. Ask the admin.",
        ));
    }
    for identity in identities {
        // The owner's link, made by the admin, stays as it is: the server's own token reads the owner's viewing.
        if identity.owner && state.media_servers.owner_user(identity.media_server_id)? == Some(user.id) {
            continue;
        }
        state.media_servers.link_identity(user.id, identity)?;
    }
    state.publish("users", json!({"id": user.id}));
    state.publish("media-servers", json!({}));
    Ok(user)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct JellyfinCredentials {
    server_id: i64,
    username: String,
    password: String,
}

async fn jellyfin_sign_in(
    State(state): State<AppState>,
    headers: HeaderMap,
    crate::login_guard::ClientIp(ip): crate::login_guard::ClientIp,
    jar: CookieJar,
    Json(body): Json<JellyfinCredentials>,
) -> ApiResult<(CookieJar, Json<Value>)> {
    sign_in_allowed(&state)?;
    // Counted apart from the sign-in with a password of AlphaReign's own.
    let counted = format!("jellyfin:{}:{}", body.server_id, body.username);
    state.login_guard.check(ip, &counted)?;
    let identity = match state.media_servers.jellyfin_sign_in(body.server_id, &body.username, &body.password).await {
        Ok(identity) => identity,
        Err(ar_mediaservers::MediaServerError::Refused(_)) => {
            // Slow down guessing.
            state.login_guard.wrong(ip, &counted);
            tokio::time::sleep(std::time::Duration::from_millis(750)).await;
            tracing::warn!(user = %body.username.trim(), "failed sign-in with Jellyfin");
            return Err(ApiError::new(
                axum::http::StatusCode::UNAUTHORIZED,
                "bad_credentials",
                "The user name or password is wrong.",
            ));
        }
        Err(other) => return Err(other.into()),
    };
    state.login_guard.right(ip, &counted);
    let user = user_for_identities(&state, &[identity])?;
    let cookie = auth::start_session(&state, &user, &headers)?;
    Ok((jar.add(cookie), Json(json!({"user": user}))))
}

/// Plex sign-ins in progress: a secret ticket, known only to the browser that started the
/// sign-in, to the number of the PIN at plex.tv and the time it was made. PIN numbers can be
/// guessed; the ticket cannot, so nobody else can pick up a sign-in that a person approves.
static PLEX_TICKETS: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<String, (i64, i64)>>> =
    std::sync::LazyLock::new(Default::default);
static PLEX_RATE: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<std::net::IpAddr, Vec<std::time::Instant>>>,
> = std::sync::LazyLock::new(Default::default);
const PLEX_TICKET_SECONDS: i64 = 15 * 60;
const PLEX_TICKET_CAP: usize = 200;

async fn issue_plex_ticket(state: &AppState) -> ApiResult<Json<Value>> {
    {
        let mut tickets = PLEX_TICKETS.lock().unwrap_or_else(|p| p.into_inner());
        tickets.retain(|_, (_, made)| now() - *made < PLEX_TICKET_SECONDS);
        if tickets.len() >= PLEX_TICKET_CAP {
            return Err(ApiError::new(
                axum::http::StatusCode::TOO_MANY_REQUESTS,
                "too_many_tries",
                "Too many Plex sign-ins are waiting right now. Try again in a few minutes.",
            ));
        }
    }
    let pin = state.media_servers.plex_start().await?;
    let ticket = auth::random_token();
    {
        let mut tickets = PLEX_TICKETS.lock().unwrap_or_else(|p| p.into_inner());
        tickets.retain(|_, (_, made)| now() - *made < PLEX_TICKET_SECONDS);
        if tickets.len() >= PLEX_TICKET_CAP {
            return Err(ApiError::new(
                axum::http::StatusCode::TOO_MANY_REQUESTS,
                "too_many_tries",
                "Too many Plex sign-ins are waiting right now. Try again in a few minutes.",
            ));
        }
        tickets.insert(ticket.clone(), (pin.id, now()));
    }
    Ok(Json(json!({"signIn": {"ticket": ticket, "authUrl": pin.auth_url}})))
}

/// Start a sign-in with a Plex account (or start linking one when already signed in).
async fn plex_start(
    State(state): State<AppState>,
    auth::OptionalUser(caller): auth::OptionalUser,
    crate::login_guard::ClientIp(ip): crate::login_guard::ClientIp,
) -> ApiResult<Json<Value>> {
    if caller.is_none() {
        sign_in_allowed(&state)?;
        if let Some(ip) = ip {
            let now_inst = std::time::Instant::now();
            let window = std::time::Duration::from_secs(PLEX_TICKET_SECONDS as u64);
            let mut rate = PLEX_RATE.lock().unwrap_or_else(|p| p.into_inner());
            if rate.len() > 5_000 {
                rate.retain(|_, list| {
                    list.retain(|t| now_inst.duration_since(*t) < window);
                    !list.is_empty()
                });
            }
            let entries = rate.entry(ip).or_default();
            entries.retain(|t| now_inst.duration_since(*t) < window);
            if entries.len() >= 10 {
                return Err(ApiError::new(
                    axum::http::StatusCode::TOO_MANY_REQUESTS,
                    "too_many_tries",
                    "Too many Plex sign-ins started from this address; try again in a few minutes.",
                ));
            }
            entries.push(now_inst);
        }
    }
    issue_plex_ticket(&state).await
}

/// Start linking a Plex account for an already signed-in AlphaReign user.
async fn link_plex_start(State(state): State<AppState>, _user: User) -> ApiResult<Json<Value>> {
    issue_plex_ticket(&state).await
}

/// Has the person approved the sign-in at plex.tv? If so, they are signed in to AlphaReign.
async fn plex_finish(
    State(state): State<AppState>,
    headers: HeaderMap,
    jar: CookieJar,
    Path(ticket): Path<String>,
) -> ApiResult<(CookieJar, Json<Value>)> {
    sign_in_allowed(&state)?;
    let pin = PLEX_TICKETS
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(&ticket)
        .filter(|(_, made)| now() - *made < PLEX_TICKET_SECONDS)
        .map(|(pin, _)| *pin);
    let Some(pin) = pin else {
        return Err(ApiError::not_found("The Plex sign-in ran out of time. Start it again."));
    };
    let Some(identities) = state.media_servers.plex_identities(pin).await? else {
        return Ok((jar, Json(json!({"approved": false}))));
    };
    PLEX_TICKETS.lock().unwrap_or_else(|p| p.into_inner()).remove(&ticket);
    let user = user_for_identities(&state, &identities)?;
    let cookie = auth::start_session(&state, &user, &headers)?;
    Ok((jar.add(cookie), Json(json!({"approved": true, "user": user}))))
}

// ----- linking your own media server accounts ---------------------------------------

/// The media servers, and which account on each is yours. With a link AlphaReign knows what you watched there.
async fn my_links(State(state): State<AppState>, user: User) -> ApiResult<Json<Value>> {
    let servers: Vec<Value> = state
        .media_servers
        .list()?
        .into_iter()
        .filter(|server| server.enabled)
        .map(|server| {
            let mine = server.accounts.iter().find(|account| account.user_id == user.id);
            json!({
                "id": server.id,
                "kind": server.kind,
                "name": server.name,
                "linkedAs": mine.map(|account| account.server_username.clone().unwrap_or_else(|| "linked".into())),
            })
        })
        .collect();
    Ok(Json(json!({"servers": servers})))
}

/// The identity is tied to the signed-in user, unless it already belongs to someone else.
fn link_to(state: &AppState, user: &User, identity: &ServerIdentity) -> ApiResult<()> {
    if let Some(owner) = state.media_servers.user_of(identity)?
        && owner != user.id
    {
        return Err(ApiError::conflict("That account is already linked to another AlphaReign user."));
    }
    state.media_servers.link_identity(user.id, identity)?;
    state.publish("media-servers", json!({}));
    state.publish("users", json!({"id": user.id}));
    Ok(())
}

async fn link_jellyfin(
    State(state): State<AppState>,
    user: User,
    Json(body): Json<JellyfinCredentials>,
) -> ApiResult<Json<Value>> {
    let identity = match state.media_servers.jellyfin_sign_in(body.server_id, &body.username, &body.password).await {
        Ok(identity) => identity,
        Err(ar_mediaservers::MediaServerError::Refused(_)) => {
            tokio::time::sleep(std::time::Duration::from_millis(750)).await;
            return Err(ApiError::bad_request("The Jellyfin user name or password is wrong."));
        }
        Err(other) => return Err(other.into()),
    };
    link_to(&state, &user, &identity)?;
    Ok(Json(json!({"ok": true})))
}

/// Finish a Plex sign-in that was started with `POST /auth/plex`, and link the account to the signed-in user.
async fn link_plex(State(state): State<AppState>, user: User, Path(ticket): Path<String>) -> ApiResult<Json<Value>> {
    let pin = PLEX_TICKETS
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(&ticket)
        .filter(|(_, made)| now() - *made < PLEX_TICKET_SECONDS)
        .map(|(pin, _)| *pin);
    let Some(pin) = pin else {
        return Err(ApiError::not_found("The Plex sign-in ran out of time. Start it again."));
    };
    let Some(identities) = state.media_servers.plex_identities(pin).await? else {
        return Ok(Json(json!({"approved": false})));
    };
    PLEX_TICKETS.lock().unwrap_or_else(|p| p.into_inner()).remove(&ticket);
    if identities.is_empty() {
        return Err(ApiError::conflict("That Plex account has no access to a Plex server AlphaReign knows."));
    }
    for identity in &identities {
        link_to(&state, &user, identity)?;
    }
    Ok(Json(json!({"approved": true})))
}

async fn unlink(State(state): State<AppState>, user: User, Path(server): Path<i64>) -> ApiResult<Json<Value>> {
    state.media_servers.link_account(server, user.id, None)?;
    state.publish("media-servers", json!({}));
    state.publish("users", json!({"id": user.id}));
    Ok(Json(json!({"ok": true})))
}

#[derive(Deserialize)]
struct LibraryView {
    /// The libraries to leave out of "All libraries" and the home.
    hidden: Vec<i64>,
}

/// A person chooses which of their libraries are left out of "All libraries" and the home.
async fn set_library_view(
    State(state): State<AppState>,
    user: User,
    Json(body): Json<LibraryView>,
) -> ApiResult<Json<Value>> {
    crate::access::set_hidden_libraries(&state.db, user.id, &body.hidden)?;
    Ok(Json(json!({"hidden": crate::access::hidden_libraries(&state.db, user.id)?})))
}
