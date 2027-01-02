//! Sign-in for native apps: a token per device, made from a name and password or from a code shown
//! on a TV and confirmed by the person signed in elsewhere. Sent as `Authorization: Bearer <token>`.
//! Listed and revoked on the account page. Contract in docs/streaming/api.md.

use std::time::Duration;

use ar_db::rusqlite::{OptionalExtension, params};
use ar_db::{Db, now};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use hmac::{Hmac, KeyInit, Mac};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::Sha256;

use crate::AppState;
use crate::auth::{self, User};
use crate::error::{ApiError, ApiResult};
use crate::login_guard::ClientIp;
use crate::media_server_routes::internal_token;

/// How long a TV code can be confirmed, and how often the TV should ask.
const CODE_SECONDS: i64 = 600;
const POLL_SECONDS: i64 = 3;
/// Letters and digits that are not mistaken for each other on a TV (no 0/O, 1/I/L).
const CODE_ALPHABET: &[u8] = b"ABCDEFGHJKMNPQRSTUVWXYZ23456789";

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/auth/devices", post(sign_in).get(list))
        .route("/auth/devices/{id}", delete(revoke))
        .route("/auth/devices/key", get(own_key))
        .route("/auth/devices/code", post(new_code))
        .route("/auth/devices/code/confirm", post(confirm_code))
        .route("/auth/devices/code/poll", post(poll_code))
}

fn device_name(name: &str) -> ApiResult<String> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 80 {
        return Err(ApiError::bad_request("Give the device a name of 1 to 80 characters."));
    }
    Ok(name.to_string())
}

/// A new device for a user: returns its id and the token (shown once).
fn add_device(db: &Db, user_id: i64, name: &str) -> ApiResult<(i64, String)> {
    let token = auth::random_token();
    let conn = db.write();
    conn.execute(
        "INSERT INTO device (user_id, name, token_hash, created_at) VALUES (?1, ?2, ?3, ?4)",
        params![user_id, name, auth::token_hash(&token), now()],
    )?;
    Ok((conn.last_insert_rowid(), token))
}

/// The user a device token belongs to (not for a disabled user). Notes when it was last used, at
/// most every five minutes.
pub fn user_for_device(db: &Db, token: &str) -> ApiResult<Option<User>> {
    let hash = auth::token_hash(token);
    let conn = db.read()?;
    let found = conn
        .query_row(
            "SELECT d.id, d.last_used_at, u.id, u.username, u.display_name, u.role, d.profile_id
               FROM device d JOIN user u ON u.id = d.user_id
              WHERE d.token_hash = ?1 AND u.disabled = 0",
            [&hash],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, Option<i64>>(1)?,
                    User { id: r.get(2)?, username: r.get(3)?, display_name: r.get(4)?, role: r.get(5)?, child: None },
                    r.get::<_, Option<i64>>(6)?,
                ))
            },
        )
        .optional()?;
    let Some((id, last, user, profile)) = found else { return Ok(None) };
    let user = crate::profiles::acting(&conn, user, profile)?;
    drop(conn);
    let t = now();
    if last.is_none_or(|l| t - l > 300) {
        db.write().execute("UPDATE device SET last_used_at = ?1 WHERE id = ?2", params![t, id])?;
    }
    Ok(user)
}

/// The answer to a sign-in: the token, and what the app needs to know this server again.
fn signed_in(state: &AppState, id: i64, token: &str, user: &User) -> ApiResult<Json<Value>> {
    Ok(Json(json!({
        "token": token, "deviceId": id, "user": user,
        "serverId": server_id(state)?, "serverKey": server_key(state, id)?,
    })))
}

/// This server's own id: random, made once and kept in the database. Not a secret.
pub fn server_id(state: &AppState) -> ApiResult<String> {
    let mut id = internal_token(state, "internal.server_id")?;
    id.truncate(32);
    Ok(id)
}

fn hmac(key: &str, message: &str) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(key.as_bytes()).expect("HMAC takes a key of any length");
    mac.update(message.as_bytes());
    hex::encode(mac.finalize().into_bytes())
}

/// The secret one device and this server share, by which the server proves itself to that device.
/// Worked out from a secret of the server, so nothing more is stored for a device.
fn server_key(state: &AppState, device_id: i64) -> ApiResult<String> {
    Ok(hmac(&internal_token(state, "internal.server_secret")?, &format!("device:{device_id}")))
}

/// The answer to a device's challenge: only the server the device signed in to can work it out.
/// The same for a device that does not exist, so it tells a stranger nothing.
pub fn proof(state: &AppState, device_id: i64, challenge: &str) -> ApiResult<String> {
    if !(16..=200).contains(&challenge.len()) {
        return Err(ApiError::bad_request("A challenge has 16 to 200 characters."));
    }
    Ok(hmac(&server_key(state, device_id)?, challenge))
}

/// The device a request comes from (id and name), when it was sent with a device's token.
pub fn device_of(db: &Db, headers: &HeaderMap) -> ApiResult<Option<(i64, String)>> {
    let Some(token) =
        headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer "))
    else {
        return Ok(None);
    };
    Ok(db
        .read()?
        .query_row("SELECT id, name FROM device WHERE token_hash = ?1", [auth::token_hash(token.trim())], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .optional()?)
}

/// "Chrome on macOS", from what a browser says of itself: enough to know one device from another,
/// and no more.
pub fn browser_name(headers: &HeaderMap) -> String {
    let agent = headers.get(header::USER_AGENT).and_then(|v| v.to_str().ok()).unwrap_or("");
    let first =
        |list: &[(&str, &'static str)]| list.iter().find(|(mark, _)| agent.contains(mark)).map(|(_, name)| *name);
    // In this order: Edge and Chrome say Safari too, and an iPhone says Mac OS X.
    let browser = first(&[
        ("Edg/", "Edge"),
        ("OPR/", "Opera"),
        ("Firefox/", "Firefox"),
        ("Chrome/", "Chrome"),
        ("Safari/", "Safari"),
    ]);
    let system = first(&[
        ("iPhone", "iPhone"),
        ("iPad", "iPad"),
        ("Android", "Android"),
        ("Windows", "Windows"),
        ("Mac OS X", "macOS"),
        ("CrOS", "ChromeOS"),
        ("Linux", "Linux"),
    ]);
    match (browser, system) {
        (Some(b), Some(s)) => format!("{b} on {s}"),
        (Some(b), None) => b.into(),
        _ => "Unknown device".into(),
    }
}

/// The browser's own version, such as "141": after an update it may play what it did not.
pub fn browser_version(headers: &HeaderMap) -> String {
    let agent = headers.get(header::USER_AGENT).and_then(|v| v.to_str().ok()).unwrap_or("");
    // In the order of `browser_name`. Safari says its version beside the word Version.
    let marks = ["Edg/", "OPR/", "Firefox/", "Chrome/", "Version/"];
    let after = marks.iter().find_map(|mark| agent.split_once(mark)).map_or("", |(_, rest)| rest);
    after.chars().take_while(|c| c.is_ascii_digit() || *c == '.').take(20).collect()
}

/// The server's id and key for a device that signed in before there were any.
async fn own_key(State(state): State<AppState>, _user: User, headers: HeaderMap) -> ApiResult<Json<Value>> {
    let (id, _) = device_of(&state.db, &headers)?
        .ok_or_else(|| ApiError::bad_request("Only a device that is signed in has a key."))?;
    Ok(Json(json!({"deviceId": id, "serverId": server_id(&state)?, "serverKey": server_key(&state, id)?})))
}

#[derive(Deserialize)]
struct SignIn {
    username: String,
    password: String,
    name: String,
}

/// Name and password once; the device keeps the token.
async fn sign_in(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    Json(body): Json<SignIn>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let name = device_name(&body.name)?;
    state.login_guard.check(ip, &body.username)?;
    let db = state.db.clone();
    let (username, password) = (body.username.clone(), body.password.clone());
    let found = tokio::task::spawn_blocking(move || auth::check_login(&db, &username, &password))
        .await
        .map_err(|e| ApiError::internal(e.to_string()))??;
    let Some(user) = found else {
        state.login_guard.wrong(ip, &body.username);
        tokio::time::sleep(Duration::from_millis(750)).await;
        tracing::warn!(user = %body.username.trim(), "failed sign-in of a device");
        return Err(ApiError::new(StatusCode::UNAUTHORIZED, "bad_credentials", "The user name or password is wrong."));
    };
    state.login_guard.right(ip, &body.username);
    let (id, token) = add_device(&state.db, user.id, &name)?;
    tracing::info!(user = %user.username, device = %name, "device signed in");
    state.publish("users", json!({}));
    Ok((StatusCode::CREATED, signed_in(&state, id, &token, &user)?))
}

/// The person's devices, newest first (an admin sees everyone's). `current` is the one that asks; a browser is none.
async fn list(State(state): State<AppState>, user: User, headers: HeaderMap) -> ApiResult<Json<Value>> {
    let asks = device_of(&state.db, &headers)?.map(|(id, _)| id);
    let conn = state.db.read()?;
    let mut stmt = conn.prepare(
        "SELECT d.id, d.name, d.created_at, d.last_used_at, u.username, d.user_id FROM device d JOIN user u ON u.id = d.user_id
          WHERE d.user_id = ?1 OR ?2 ORDER BY d.created_at DESC",
    )?;
    let devices = stmt
        .query_map(params![user.id, user.is_admin()], |r| {
            Ok(json!({
                "id": r.get::<_, i64>(0)?, "name": r.get::<_, String>(1)?, "createdAt": r.get::<_, i64>(2)?,
                "lastUsedAt": r.get::<_, Option<i64>>(3)?, "username": r.get::<_, String>(4)?,
                "mine": r.get::<_, i64>(5)? == user.id, "current": Some(r.get::<_, i64>(0)?) == asks,
            }))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Json(json!({"devices": devices})))
}

/// After a device was signed out: what still plays on it ends now, and so does its event stream.
pub fn forget_signed_out(state: &AppState) -> ApiResult<()> {
    for (session, device) in state.streaming.on_devices() {
        let there: bool =
            state.db.read()?.query_row("SELECT EXISTS(SELECT 1 FROM device WHERE id = ?1)", [device], |r| r.get(0))?;
        if !there {
            state.streaming.end(&session);
            state.publish("playback", json!({"sessionId": session, "state": "ended"}));
        }
    }
    state.publish("users", json!({}));
    Ok(())
}

/// Sign a device out: its token stops working at once.
async fn revoke(State(state): State<AppState>, user: User, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    let gone = state
        .db
        .write()
        .execute("DELETE FROM device WHERE id = ?1 AND (user_id = ?2 OR ?3)", params![id, user.id, user.is_admin()])?;
    if gone == 0 {
        return Err(ApiError::not_found("There is no such device."));
    }
    tracing::info!(by = %user.username, device = id, "device signed out");
    forget_signed_out(&state)?;
    Ok(Json(json!({"ok": true})))
}

#[derive(Deserialize)]
struct NewCode {
    name: String,
}

fn random_code() -> String {
    let limit = 256 - (256 % CODE_ALPHABET.len());
    let mut chars = String::with_capacity(8);
    while chars.len() < 8 {
        let b = rand::random::<u8>() as usize;
        if b < limit {
            chars.push(CODE_ALPHABET[b % CODE_ALPHABET.len()] as char);
        }
    }
    format!("{}-{}", &chars[..4], &chars[4..])
}

/// Per-IP throttle so one unauthenticated address cannot exhaust all 50 waiting device codes.
static CODE_RATE: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<std::net::IpAddr, Vec<std::time::Instant>>>,
> = std::sync::LazyLock::new(Default::default);

/// A TV asks for a code to show. No sign-in needed; the code does nothing until a signed-in person
/// confirms it.
async fn new_code(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    Json(body): Json<NewCode>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let name = device_name(&body.name)?;
    if let Some(ip) = ip {
        let now_inst = std::time::Instant::now();
        let window = Duration::from_secs(CODE_SECONDS as u64);
        let mut rate = CODE_RATE.lock().unwrap_or_else(|p| p.into_inner());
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
                StatusCode::TOO_MANY_REQUESTS,
                "too_many_codes",
                "Too many codes requested from this address; try again in a few minutes.",
            ));
        }
        entries.push(now_inst);
    }
    let poll = auth::random_token();
    let t = now();
    let conn = state.db.write();
    conn.execute("DELETE FROM device_code WHERE expires_at < ?1", [t])?;
    let waiting: i64 = conn.query_row("SELECT count(*) FROM device_code", [], |r| r.get(0))?;
    if waiting >= 50 {
        return Err(ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "too_many_codes",
            "Too many codes wait; try again in a few minutes.",
        ));
    }
    let code = random_code();
    conn.execute(
        "INSERT INTO device_code (code, poll_hash, name, created_at, expires_at) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![code, auth::token_hash(&poll), name, t, t + CODE_SECONDS],
    )?;
    Ok((
        StatusCode::CREATED,
        Json(json!({"code": code, "pollToken": poll, "expiresIn": CODE_SECONDS, "interval": POLL_SECONDS})),
    ))
}

#[derive(Deserialize)]
struct ConfirmCode {
    code: String,
}

/// A signed-in person confirms the code a TV shows; the TV's next poll gets its token.
async fn confirm_code(
    State(state): State<AppState>,
    user: User,
    ClientIp(ip): ClientIp,
    Json(body): Json<ConfirmCode>,
) -> ApiResult<Json<Value>> {
    // Codes are typed by hand: case and the dash do not matter.
    let typed: String =
        body.code.chars().filter(|c| c.is_ascii_alphanumeric()).map(|c| c.to_ascii_uppercase()).collect();
    if typed.len() != 8 {
        return Err(ApiError::bad_request("A code has eight letters and digits."));
    }
    let code = format!("{}-{}", &typed[..4], &typed[4..]);
    let guard_key = format!("device_code:{}", user.username);
    state.login_guard.check(ip, &guard_key)?;
    let name: Option<String> = {
        let conn = state.db.write();
        let name = conn
            .query_row(
                "SELECT name FROM device_code WHERE code = ?1 AND expires_at > ?2 AND user_id IS NULL",
                params![code, now()],
                |r| r.get(0),
            )
            .optional()?;
        if name.is_some() {
            conn.execute("UPDATE device_code SET user_id = ?1 WHERE code = ?2", params![user.id, code])?;
        }
        name
    };
    let Some(name) = name else {
        state.login_guard.wrong(ip, &guard_key);
        return Err(ApiError::not_found("That code is not waiting. Codes last ten minutes; ask the TV for a new one."));
    };
    state.login_guard.right(ip, &guard_key);
    tracing::info!(user = %user.username, device = %name, "device code confirmed");
    Ok(Json(json!({"name": name})))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PollCode {
    poll_token: String,
}

/// The TV asks whether its code was confirmed: 202 while waiting, 200 with the token once, 404
/// when the code expired.
async fn poll_code(State(state): State<AppState>, Json(body): Json<PollCode>) -> ApiResult<(StatusCode, Json<Value>)> {
    let hash = auth::token_hash(&body.poll_token);
    let t = now();
    let found: Option<(String, i64, Option<i64>)> = {
        let row: Option<(String, i64, Option<i64>)> = state
            .db
            .read()?
            .query_row("SELECT name, expires_at, user_id FROM device_code WHERE poll_hash = ?1", [&hash], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .optional()?;
        match &row {
            // Only the call that takes the code away gets the token: two at once get one device.
            Some((_, expires, user_id)) if user_id.is_some() || *expires <= t => {
                let taken = state.db.write().execute("DELETE FROM device_code WHERE poll_hash = ?1", [&hash])? > 0;
                row.filter(|_| taken)
            }
            _ => row,
        }
    };
    match found {
        Some((name, expires, Some(user_id))) if expires > t => {
            let user = auth::user_by_id(&state.db, user_id)?.ok_or_else(ApiError::unauthorized)?;
            let (id, token) = add_device(&state.db, user_id, &name)?;
            tracing::info!(user = %user.username, device = %name, "device signed in by code");
            state.publish("users", json!({}));
            Ok((StatusCode::OK, signed_in(&state, id, &token, &user)?))
        }
        Some((_, expires, None)) if expires > t => {
            Ok((StatusCode::ACCEPTED, Json(json!({"waiting": true, "interval": POLL_SECONDS}))))
        }
        _ => Err(ApiError::not_found("That code expired. Ask for a new one.")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_are_easy_to_read() {
        for _ in 0..200 {
            let c = random_code();
            assert_eq!(c.len(), 9);
            assert_eq!(&c[4..5], "-");
            assert!(c.chars().all(|ch| ch == '-' || CODE_ALPHABET.contains(&(ch as u8))), "{c}");
        }
    }

    #[test]
    fn the_proof_is_plain_hmac_sha256() {
        // RFC 4231, test case 2.
        assert_eq!(
            hmac("Jefe", "what do ya want for nothing?"),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
    }

    #[test]
    fn device_tokens() {
        let db = Db::open_temp().unwrap();
        let user = auth::create_user(&db, "viewer", "a long password", "user").unwrap();
        let (id, token) = add_device(&db, user.id, "Living room TV").unwrap();
        assert_eq!(user_for_device(&db, &token).unwrap().map(|u| u.id), Some(user.id));
        assert!(user_for_device(&db, "not a token").unwrap().is_none());
        db.write().execute("UPDATE user SET disabled = 1 WHERE id = ?1", [user.id]).unwrap();
        assert!(user_for_device(&db, &token).unwrap().is_none());
        db.write().execute("DELETE FROM device WHERE id = ?1", [id]).unwrap();
        db.write().execute("UPDATE user SET disabled = 0 WHERE id = ?1", [user.id]).unwrap();
        assert!(user_for_device(&db, &token).unwrap().is_none());
    }
}
