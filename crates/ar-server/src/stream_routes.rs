//! Watching in AlphaReign: `/api/v1/play/...` to start, report on and end a session, and
//! `/stream/{token}/...` for the playlists, segments and the file itself. The contract is in
//! docs/streaming/api.md.
//!
//! The media routes sit outside the compression layer (video does not compress, and a gzip
//! stream breaks byte ranges) and outside the slow-request log (a segment request may wait for
//! ffmpeg on purpose).

use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Wake, Waker};
use std::time::Instant;

use ar_db::rusqlite::OptionalExtension;
use ar_stream::line::{Meter, Wait, Waiting};
use axum::body::Body;
use axum::extract::{Path, Query, Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use futures_util::Stream;
use serde::Deserialize;
use serde_json::{Value, json};
use tower::ServiceExt;

use crate::AppState;
use crate::auth::{Admin, User};
use crate::error::{ApiError, ApiResult};
use crate::login_guard::PeerIp;

impl From<ar_stream::Error> for ApiError {
    fn from(e: ar_stream::Error) -> Self {
        use ar_stream::Error as E;
        match e {
            E::Db(inner) => inner.into(),
            E::NotFound => Self::not_found("That item has no file to play."),
            E::Invalid(why) => Self::bad_request(&why),
            E::Disabled => Self::new(StatusCode::FORBIDDEN, "streaming_off", e.to_string()),
            E::Busy => Self::new(StatusCode::SERVICE_UNAVAILABLE, "server_busy", e.to_string()),
            E::NoWayLeft(why) => Self::new(StatusCode::CONFLICT, "no_way_left", why),
            E::TooSlow => Self::new(StatusCode::CONFLICT, "too_slow", e.to_string()),
            E::NotPlayable(why) => Self::new(StatusCode::CONFLICT, "not_playable", why),
            E::Timeout => Self::new(StatusCode::SERVICE_UNAVAILABLE, "not_ready", e.to_string()),
            E::Tool(why) => Self::new(StatusCode::SERVICE_UNAVAILABLE, "ffmpeg_missing", why),
            other => {
                tracing::warn!(error = %other, "a stream failed");
                Self::new(StatusCode::INTERNAL_SERVER_ERROR, "stream_failed", other.to_string())
            }
        }
    }
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/play/sessions", post(start).get(list))
        .route("/play/sessions/{id}", axum::routing::delete(end))
        .route("/play/sessions/{id}/progress", post(progress))
        .route("/play/positions/{item_id}", get(position).put(set_position).delete(clear_position))
        .route("/play/continue", get(continue_watching))
        .route("/play/next-up", get(next_up))
        .route("/play/home", get(home))
        .route("/play/titles/{id}/play", get(title_play))
        .route("/play/titles/{id}/choice", axum::routing::put(choose_tracks))
        .route("/play/choices", get(choices))
        .route("/play/capabilities", get(capabilities).post(test_again))
        .route("/play/files/{id}/facts", get(file_facts).post(read_file_facts))
}

/// The media routes, to be merged outside the compression layer.
pub fn media() -> Router<AppState> {
    Router::new()
        .route("/stream/{token}/file", get(file))
        .route("/stream/{token}/master.m3u8", get(master))
        .route("/stream/{token}/v/index.m3u8", get(video_playlist))
        .route("/stream/{token}/v/init.mp4", get(video_init))
        .route("/stream/{token}/v/{segment}", get(video_segment))
        .route("/stream/{token}/a/{track}/index.m3u8", get(audio_playlist))
        .route("/stream/{token}/a/{track}/init.mp4", get(audio_init))
        .route("/stream/{token}/a/{track}/{segment}", get(audio_segment))
        .route("/stream/{token}/s/{track}/index.m3u8", get(subtitle_playlist))
        .route("/stream/{token}/s/{file}", get(subtitle_file))
        .route("/stream/{token}/fonts/{file}", get(font_file))
        .route("/stream/{token}/previews/{file}", get(preview_file))
}

async fn start(
    State(state): State<AppState>,
    user: User,
    PeerIp(peer): PeerIp,
    headers: HeaderMap,
    Json(mut body): Json<ar_stream::StartRequest>,
) -> ApiResult<Json<Value>> {
    if !crate::access::may_see_item(&state.db, &user, body.item_id)? {
        return Err(ApiError::not_found("That item has no file to play."));
    }
    let remote = crate::access::is_remote_for(peer, &headers, &state.settings);
    let limit = crate::access::stream_limit(&state.db, &state.settings, &user, remote)?;
    let device = crate::devices::device_of(&state.db, &headers)?;
    body.viewer = ar_stream::plays::Viewer {
        device_id: device.as_ref().map(|d| d.0),
        app_version: match &device {
            Some(_) => body.app_version.take().unwrap_or_default().trim().chars().take(40).collect(),
            None => crate::devices::browser_version(&headers),
        },
        device: device.map_or_else(|| crate::devices::browser_name(&headers), |d| d.1),
        remote,
    };
    let before = body.previous.as_ref().map(|p| p.session_id.clone());
    let started = state.streaming.start(user.id, body, limit).await?;
    if let Some(id) = before {
        state.publish("playback", json!({"sessionId": id, "state": "ended"}));
    }
    state.publish("playback", json!({"sessionId": started.session_id, "state": "started"}));
    Ok(Json(serde_json::to_value(started).unwrap_or(Value::Null)))
}

/// A title's name, season, episode, episode name and id, for Now playing.
type Watched = (String, Option<i64>, Option<i64>, Option<String>, i64);

async fn list(State(state): State<AppState>, user: User) -> ApiResult<Json<Value>> {
    let all = state.streaming.sessions();
    let mine: Vec<_> = all.into_iter().filter(|s| user.is_admin() || s.user_id == user.id).collect();
    let db = state.db.read()?;
    let mut sessions = Vec::with_capacity(mine.len());
    for s in mine {
        let mut v = serde_json::to_value(&s).unwrap_or(Value::Null);
        // Who is watching and what, in words, for Now playing.
        let who: Option<String> = db
            .query_row("SELECT COALESCE(display_name, username) FROM user WHERE id = ?1", [s.user_id], |r| r.get(0))
            .optional()?;
        let what: Option<Watched> = db
            .query_row(
                "SELECT t.name, i.season_number, i.episode_number, i.name, t.id
                   FROM item i JOIN title t ON t.id = i.title_id WHERE i.id = ?1",
                [s.item_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()?;
        if let Value::Object(map) = &mut v {
            map.insert("userName".into(), json!(who));
            if let Some((title, season, episode, name, title_id)) = what {
                map.insert("title".into(), json!(title));
                map.insert("titleId".into(), json!(title_id));
                map.insert("season".into(), json!(season));
                map.insert("episode".into(), json!(episode));
                map.insert("episodeName".into(), json!(name));
            }
        }
        sessions.push(v);
    }
    let mut body = json!({"sessions": sessions});
    if user.is_admin() {
        let (budget, in_use, working) = state.streaming.load();
        body["load"] =
            json!({"budget": budget, "inUse": in_use, "working": working, "admitting": state.streaming.budget()});
    }
    Ok(Json(body))
}

fn owned(state: &AppState, user: &User, id: &str) -> ApiResult<std::sync::Arc<ar_stream::session::Session>> {
    let session = state.streaming.by_id(id).ok_or_else(|| ApiError::not_found("That session has ended."))?;
    if session.user_id != user.id && !user.is_admin() {
        return Err(ApiError::not_found("That session has ended."));
    }
    Ok(session)
}

#[derive(Deserialize)]
struct EndAt {
    /// Where the viewer was. Given with the end, it cannot arrive after it.
    position: Option<f64>,
}

async fn end(
    State(state): State<AppState>,
    user: User,
    Path(id): Path<String>,
    Query(at): Query<EndAt>,
) -> ApiResult<StatusCode> {
    let session = owned(&state, &user, &id)?;
    // After the state `ended` everything is said: the position would put a watched episode back into Continue watching.
    let done = session.done.load(std::sync::atomic::Ordering::Relaxed);
    if let Some(position) = at.position.filter(|p| p.is_finite() && *p >= 0.0 && !done) {
        note_progress(&state, &session, position, true, false)?;
    }
    state.streaming.end(&id);
    state.publish("playback", json!({"sessionId": id, "state": "ended"}));
    Ok(StatusCode::NO_CONTENT)
}

/// Store where the viewer is, and mark the item watched when that is far enough. True the first
/// time it is.
fn note_progress(
    state: &AppState,
    session: &ar_stream::session::Session,
    position: f64,
    paused: bool,
    ended: bool,
) -> ApiResult<bool> {
    let watched = state.streaming.progress(session, position, paused, ended)?;
    if watched {
        if let Err(e) = state.lifecycle.record_watched(session.user_id, session.item_id, ar_db::now(), None) {
            tracing::warn!(error = %e, item = session.item_id, "could not mark an item watched after playing it");
        }
        state.publish("titles", json!({}));
    }
    Ok(watched)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Progress {
    position: f64,
    #[serde(default)]
    paused: Option<bool>,
    #[serde(default)]
    state: Option<String>,
    #[serde(default)]
    stalls: Option<u32>,
    #[serde(default)]
    stall_ms: Option<u64>,
    /// Bits a second the player gets when it loads, as it measured it.
    #[serde(default)]
    line_bits: Option<f64>,
    /// With the state `failed`: what the player says about it.
    #[serde(default)]
    failure: Option<Failure>,
}

#[derive(Deserialize)]
struct Failure {
    #[serde(default)]
    codes: Vec<String>,
    /// Which try it was: chosen, again, soundConverted or allConverted.
    #[serde(default)]
    way: Option<String>,
}

async fn progress(
    State(state): State<AppState>,
    user: User,
    Path(id): Path<String>,
    Json(body): Json<Progress>,
) -> ApiResult<Json<Value>> {
    let session = owned(&state, &user, &id)?;
    if !body.position.is_finite() || body.position < 0.0 {
        return Err(ApiError::bad_request("The position must be a number of seconds."));
    }
    if body.state.as_deref() == Some("failed") {
        // Only for the log. The position is not stored: a film that does not start would lose its place.
        let failure = body.failure.unwrap_or(Failure { codes: Vec::new(), way: None });
        let error = format!(
            "on the device: {} (try: {})",
            if failure.codes.is_empty() { "no details".into() } else { failure.codes.join(", ") },
            failure.way.as_deref().unwrap_or("not said"),
        );
        let v = &session.viewer;
        state.streaming.log_failure(session.user_id, session.item_id, &v.device, &v.app_version, Some(&id), &error);
        session.touch();
        return Ok(Json(json!({"watched": false})));
    }
    let paused = body.paused.unwrap_or_else(|| body.state.as_deref() == Some("paused"));
    let ended = body.state.as_deref() == Some("ended");
    if let Some(bits) = body.line_bits.filter(|b| b.is_finite() && *b > 0.0) {
        session.meter.said(bits as u64, std::time::Instant::now());
    }
    let watched = note_progress(&state, &session, body.position, paused, ended)?;
    if let Some(stalls) = body.stalls {
        session.record.lock().unwrap_or_else(|p| p.into_inner()).note_stalls(stalls);
    }
    if body.stalls.unwrap_or(0) > 0 {
        tracing::debug!(session = %id, stalls = body.stalls, stall_ms = body.stall_ms, state = ?body.state, "playback stalled");
    }
    let mut answer = json!({"watched": watched});
    // Not for the last minutes: nobody wants the picture to change for the credits.
    if !ended && body.position + 180.0 < session.duration {
        match state.streaming.larger_picture(&session) {
            Ok(Some(height)) => answer["larger"] = json!({"height": height}),
            Ok(None) => {}
            Err(e) => tracing::warn!(error = %e, "whether a larger picture fits could not be looked up"),
        }
    }
    Ok(Json(answer))
}

async fn position(State(state): State<AppState>, user: User, Path(item_id): Path<i64>) -> ApiResult<Json<Value>> {
    crate::access::ensure_item(&state.db, &user, item_id)?;
    Ok(Json(json!({"position": state.streaming.position(user.id, item_id)?})))
}

#[derive(Deserialize)]
struct SetPosition {
    position: f64,
    duration: Option<f64>,
}

async fn set_position(
    State(state): State<AppState>,
    user: User,
    Path(item_id): Path<i64>,
    Json(body): Json<SetPosition>,
) -> ApiResult<StatusCode> {
    crate::access::ensure_item(&state.db, &user, item_id)?;
    if !body.position.is_finite() || body.position < 0.0 {
        return Err(ApiError::bad_request("The position must be a number of seconds."));
    }
    state.streaming.save_position(user.id, item_id, body.position, body.duration)?;
    Ok(StatusCode::NO_CONTENT)
}

/// What was picked in the player's menu. Of each: absent is unchanged, null forgets it.
#[derive(Deserialize)]
struct ChooseTracks {
    #[serde(default, deserialize_with = "named")]
    subtitle: Option<Value>,
    #[serde(default, deserialize_with = "named")]
    audio: Option<Value>,
    at: Option<i64>,
}

/// Null is a value here, not the same as absent.
fn named<'de, D: serde::Deserializer<'de>>(from: D) -> Result<Option<Value>, D::Error> {
    Value::deserialize(from).map(Some)
}

async fn choose_tracks(
    State(state): State<AppState>,
    user: User,
    Path(id): Path<i64>,
    Json(body): Json<ChooseTracks>,
) -> ApiResult<Json<Value>> {
    use ar_stream::chosen::{Change, Subtitles, read_sound};
    if !crate::access::may_see_title(&state.db, &user, id)? {
        return Err(ApiError::not_found("That title does not exist."));
    }
    let change = Change {
        subtitle: body.subtitle.map(|v| (!v.is_null()).then(|| Subtitles::read(&v)).transpose()).transpose()?,
        audio: body.audio.map(|v| (!v.is_null()).then(|| read_sound(&v)).transpose()).transpose()?,
        at: body.at,
    };
    let kept = state.streaming.choose_tracks(user.id, id, change)?;
    Ok(Json(json!({"choice": kept, "remember": state.streaming.remembers(user.id)?})))
}

async fn choices(State(state): State<AppState>, user: User) -> ApiResult<Json<Value>> {
    let mut kept = state.streaming.kept_choices(user.id, None)?;
    let mut failed = None;
    kept.retain(|k| {
        crate::access::may_see_title(&state.db, &user, k.title_id).unwrap_or_else(|e| {
            failed = Some(e);
            false
        })
    });
    failed.map_or(Ok(()), Err)?;
    Ok(Json(json!({"remember": state.streaming.remembers(user.id)?, "choices": kept})))
}

async fn continue_watching(State(state): State<AppState>, user: User) -> ApiResult<Json<Value>> {
    let positions = state.streaming.in_progress(user.id, 30)?;
    let allowed = crate::access::libraries_of(&state.db, &user)?;
    let conn = state.db.read()?;
    let mut items = Vec::new();
    for p in positions {
        // With the title, for the row of posters; items the user may no longer see are left out.
        let row = conn.query_row(
            "SELECT t.id, t.name, t.poster_path, t.backdrop_path, t.library_id, i.name, i.season_number, i.episode_number
               FROM item i JOIN title t ON t.id = i.title_id WHERE i.id = ?1",
            [p.item_id],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, Option<i64>>(4)?,
                    r.get::<_, Option<String>>(5)?,
                    r.get::<_, Option<i64>>(6)?,
                    r.get::<_, Option<i64>>(7)?,
                ))
            },
        );
        let Ok((title_id, name, poster, backdrop, library, item_name, season, episode)) = row else { continue };
        if let Some(allowed) = &allowed
            && !library.is_some_and(|l| allowed.contains(&l))
        {
            continue;
        }
        if user.child.is_some() && !crate::access::may_see_title(&state.db, &user, title_id)? {
            continue;
        }
        items.push(json!({
            "itemId": p.item_id, "position": p.position, "duration": p.duration, "updatedAt": p.updated_at,
            "titleId": title_id, "titleName": name, "posterPath": poster, "backdropPath": backdrop,
            "itemName": item_name, "seasonNumber": season, "episodeNumber": episode,
        }));
    }
    Ok(Json(json!({"items": items})))
}

async fn capabilities(State(state): State<AppState>, _admin: Admin) -> Json<Value> {
    Json(json!({"capabilities": state.streaming.capabilities(), "ffmpeg": state.streaming.ffmpeg()}))
}

async fn test_again(State(state): State<AppState>, _admin: Admin) -> Json<Value> {
    Json(json!({"capabilities": state.streaming.detect_capabilities().await}))
}

async fn file_facts(State(state): State<AppState>, _admin: Admin, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    let stored =
        ar_stream::facts::load(&state.db, id)?.ok_or_else(|| ApiError::not_found("That file was not read yet."))?;
    Ok(Json(json!({
        "facts": stored.facts,
        "keyframes": stored.keyframes.len(),
        "keyframesFrom": stored.keyframes_from,
        "error": stored.error,
    })))
}

#[derive(Deserialize)]
struct ReadFacts {
    #[serde(default)]
    packets: bool,
}

async fn read_file_facts(
    State(state): State<AppState>,
    _admin: Admin,
    Path(id): Path<i64>,
    Query(q): Query<ReadFacts>,
) -> ApiResult<Json<Value>> {
    let stored = state.streaming.read_facts(id, q.packets).await?;
    Ok(Json(
        json!({"keyframes": stored.keyframes.len(), "keyframesFrom": stored.keyframes_from, "error": stored.error}),
    ))
}

// ----- media ---------------------------------------------------------------------------------

fn session(state: &AppState, token: &str) -> Result<std::sync::Arc<ar_stream::session::Session>, StatusCode> {
    state.streaming.by_token(token).ok_or(StatusCode::NOT_FOUND)
}

fn playlist(text: String) -> Response {
    ([(header::CONTENT_TYPE, "application/vnd.apple.mpegurl"), (header::CACHE_CONTROL, "no-cache")], text)
        .into_response()
}

/// Wakes the connection when a part was read. From then on nobody waits for the disk any more: when the
/// connection does not come for it, it is the connection that is full.
struct Reading {
    connection: Waker,
    meter: Arc<Meter>,
    waiting: Mutex<Option<Waiting>>,
}

impl Wake for Reading {
    fn wake(self: Arc<Self>) {
        {
            let mut waiting = self.waiting.lock().unwrap_or_else(|p| p.into_inner());
            if waiting.take().is_some() {
                *waiting = Some(Waiting::new(&self.meter, Wait::Line));
            }
        }
        self.connection.wake_by_ref();
    }
}

/// A body that is measured while it goes out. It is asked for more when the connection took what it had.
struct Measured<S> {
    inner: S,
    meter: Arc<Meter>,
    /// The picture or the sound, and the seconds of the film in it.
    piece: Option<(bool, (f64, f64))>,
    /// Given out and not taken yet.
    out: Option<(u64, Waiting)>,
    reading: Option<Arc<Reading>>,
    bytes: u64,
}

impl<S> Measured<S> {
    fn new(inner: S, meter: Arc<Meter>, piece: Option<(bool, (f64, f64))>) -> Self {
        Measured { inner, meter, piece, out: None, reading: None, bytes: 0 }
    }
}

impl<S> Drop for Measured<S> {
    fn drop(&mut self) {
        if let Some(reading) = self.reading.take() {
            reading.waiting.lock().unwrap_or_else(|p| p.into_inner()).take();
        }
    }
}

impl<S, B, E> Stream for Measured<S>
where
    S: Stream<Item = Result<B, E>> + Unpin,
    B: AsRef<[u8]>,
{
    type Item = Result<B, E>;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let this = self.get_mut();
        if let Some((bytes, waiting)) = this.out.take() {
            drop(waiting);
            this.meter.sent(bytes, Instant::now());
            this.bytes += bytes;
        }
        if let Some(before) = this.reading.take() {
            // Its waker may live on for a while.
            before.waiting.lock().unwrap_or_else(|p| p.into_inner()).take();
        }
        let reading = Arc::new(Reading {
            connection: cx.waker().clone(),
            meter: this.meter.clone(),
            waiting: Mutex::new(Some(Waiting::new(&this.meter, Wait::Making))),
        });
        let waker = Waker::from(reading.clone());
        let Poll::Ready(next) = Pin::new(&mut this.inner).poll_next(&mut Context::from_waker(&waker)) else {
            this.reading = Some(reading);
            return Poll::Pending;
        };
        reading.waiting.lock().unwrap_or_else(|p| p.into_inner()).take();
        match &next {
            Some(Ok(b)) => this.out = Some((b.as_ref().len() as u64, Waiting::new(&this.meter, Wait::Line))),
            Some(Err(_)) => this.piece = None,
            None => {
                if let Some((picture, seconds)) = this.piece.take() {
                    this.meter.piece(picture, seconds, this.bytes);
                }
            }
        }
        Poll::Ready(next)
    }
}

/// A piece of a session, measured on its way.
async fn send_piece(
    s: &ar_stream::session::Session,
    path: std::path::PathBuf,
    kind: &'static str,
    asked: &HeaderMap,
    piece: Option<(bool, (f64, f64))>,
) -> Response {
    send_file(path, kind, asked)
        .await
        .map(|body| Body::from_stream(Measured::new(body.into_data_stream(), s.meter.clone(), piece)))
}

/// What a viewer waits for while a piece of this is made.
fn made_by(video: bool, s: &ar_stream::session::Session) -> Wait {
    if video && s.hardware().is_some() { Wait::Converting } else { Wait::Making }
}

/// A made file, whole or the part the player asks for with `Range`.
async fn send_file(path: std::path::PathBuf, kind: &'static str, asked: &HeaderMap) -> Response {
    let mut req = Request::new(Body::empty());
    // `If-Range` names a version of the file, which these answers do not carry: then the whole
    // file is the right answer.
    if let Some(range) = asked.get(header::RANGE).filter(|_| !asked.contains_key(header::IF_RANGE)) {
        req.headers_mut().insert(header::RANGE, range.clone());
    }
    match tower_http::services::ServeFile::new(&path).oneshot(req).await {
        Ok(res) if res.status().is_success() => {
            let mut response = res.map(Body::new);
            response.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static(kind));
            response.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("private, max-age=3600"));
            response
        }
        // A part past the end; the answer says how long the file is.
        Ok(res) if res.status() == StatusCode::RANGE_NOT_SATISFIABLE => res.map(Body::new),
        Ok(_) => StatusCode::NOT_FOUND.into_response(),
        Err(e) => match e {},
    }
}

fn failed(e: ar_stream::Error) -> Response {
    ApiError::from(e).into_response()
}

/// The same for a piece of the picture or the sound, with one line in the log for the play.
fn piece_failed(state: &AppState, s: &ar_stream::session::Session, e: ar_stream::Error) -> Response {
    if !s.failure_logged.swap(true, std::sync::atomic::Ordering::Relaxed) {
        let error = format!("the server could not make the stream: {e}");
        if matches!(e, ar_stream::Error::Ffmpeg(_)) {
            state.streaming.conversion_failed(s);
        }
        let v = &s.viewer;
        state.streaming.log_failure(s.user_id, s.item_id, &v.device, &v.app_version, Some(&s.id), &error);
    }
    failed(e)
}

/// The original file, with byte ranges, for direct play.
async fn file(State(state): State<AppState>, Path(token): Path<String>, request: Request) -> Response {
    let s = match session(&state, &token) {
        Ok(s) => s,
        Err(r) => return r.into_response(),
    };
    let guard = state.streaming.hold_offline_item(s.item_id);
    match tower_http::services::ServeFile::new(&s.path).oneshot(request).await {
        Ok(response) => {
            let mut response = response.map(|body| {
                let data = Measured::new(Body::new(body).into_data_stream(), s.meter.clone(), None);
                let start = (data, std::time::Instant::now(), false);
                let state = state.clone();
                let token = token.clone();
                Body::from_stream(futures_util::stream::unfold(start, move |(mut data, mut looked, ended)| {
                    let _held = &guard;
                    let (state, token) = (state.clone(), token.clone());
                    async move {
                        if ended {
                            return None;
                        }
                        let piece = futures_util::StreamExt::next(&mut data).await?;
                        if looked.elapsed() >= std::time::Duration::from_secs(2) {
                            let Some(live) = state.streaming.by_token(&token) else {
                                return Some((Err(axum::Error::new("this stream has ended")), (data, looked, true)));
                            };
                            live.touch();
                            looked = std::time::Instant::now();
                        }
                        Some((piece, (data, looked, false)))
                    }
                }))
            });
            response.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("private, no-store"));
            response
        }
        Err(e) => match e {},
    }
}

async fn master(State(state): State<AppState>, Path(token): Path<String>) -> Response {
    let s = match session(&state, &token) {
        Ok(s) => s,
        Err(r) => return r.into_response(),
    };
    if s.master.is_empty() {
        return StatusCode::NOT_FOUND.into_response();
    }
    playlist(s.master.clone())
}

async fn video_playlist(State(state): State<AppState>, Path(token): Path<String>) -> Response {
    match session(&state, &token) {
        Ok(s) if s.video.is_some() => playlist(ar_stream::plan::media_playlist(&s.grid)),
        Ok(_) => StatusCode::NOT_FOUND.into_response(),
        Err(r) => r.into_response(),
    }
}

async fn audio_playlist(State(state): State<AppState>, Path((token, track)): Path<(String, u32)>) -> Response {
    match session(&state, &token) {
        Ok(s) if s.rendition_for(false, track).is_some() => playlist(ar_stream::plan::media_playlist(&s.grid)),
        Ok(_) => StatusCode::NOT_FOUND.into_response(),
        Err(r) => r.into_response(),
    }
}

async fn init_of(state: &AppState, token: &str, video: bool, track: u32, asked: &HeaderMap) -> Response {
    let s = match session(state, token) {
        Ok(s) => s,
        Err(r) => return r.into_response(),
    };
    let Some(r) = s.rendition_for(video, track) else { return StatusCode::NOT_FOUND.into_response() };
    let waiting = Waiting::new(&s.meter, made_by(video, &s));
    let made = r.init_for(&s.id, s.first_segment()).await;
    drop(waiting);
    match made {
        Ok(path) => send_piece(&s, path, if video { "video/mp4" } else { "audio/mp4" }, asked, None).await,
        Err(e) => piece_failed(state, &s, e),
    }
}

async fn segment_of(state: &AppState, token: &str, video: bool, track: u32, name: &str, asked: &HeaderMap) -> Response {
    let s = match session(state, token) {
        Ok(s) => s,
        Err(r) => return r.into_response(),
    };
    let Some(n) = name.strip_suffix(".m4s").and_then(|n| n.parse::<usize>().ok()) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let Some(r) = s.rendition_for(video, track) else { return StatusCode::NOT_FOUND.into_response() };
    let waiting = Waiting::new(&s.meter, made_by(video, &s));
    let made = r.segment_for(&s.id, n).await;
    drop(waiting);
    match made {
        Ok(path) => {
            let start = s.grid.starts[n];
            let piece = Some((video, (start, start + s.grid.duration_of(n))));
            send_piece(&s, path, if video { "video/iso.segment" } else { "audio/iso.segment" }, asked, piece).await
        }
        Err(e) => piece_failed(state, &s, e),
    }
}

async fn video_init(State(state): State<AppState>, Path(token): Path<String>, asked: HeaderMap) -> Response {
    init_of(&state, &token, true, 0, &asked).await
}

async fn video_segment(
    State(state): State<AppState>,
    Path((token, name)): Path<(String, String)>,
    asked: HeaderMap,
) -> Response {
    segment_of(&state, &token, true, 0, &name, &asked).await
}

async fn audio_init(
    State(state): State<AppState>,
    Path((token, track)): Path<(String, u32)>,
    asked: HeaderMap,
) -> Response {
    init_of(&state, &token, false, track, &asked).await
}

async fn audio_segment(
    State(state): State<AppState>,
    Path((token, track, name)): Path<(String, u32, String)>,
    asked: HeaderMap,
) -> Response {
    segment_of(&state, &token, false, track, &name, &asked).await
}

/// A WebVTT rendition for HLS players: the whole subtitle as one segment.
async fn subtitle_playlist(State(state): State<AppState>, Path((token, track)): Path<(String, u32)>) -> Response {
    match session(&state, &token) {
        Ok(s) => playlist(ar_stream::plan::subtitle_playlist(s.duration, &format!("../{track}.hls.vtt"))),
        Err(r) => r.into_response(),
    }
}

/// A subtitle as a file: `3.vtt` (WebVTT), `3.hls.vtt` (WebVTT timed for the stream), `3.ass`,
/// `3.sup` (PGS pictures).
async fn subtitle_file(
    State(state): State<AppState>,
    Path((token, file)): Path<(String, String)>,
    asked: HeaderMap,
) -> Response {
    use ar_stream::command::SubtitleFormat;
    let s = match session(&state, &token) {
        Ok(s) => s,
        Err(r) => return r.into_response(),
    };
    let (stem, format, kind, for_hls) = if let Some(stem) = file.strip_suffix(".hls.vtt") {
        (stem, SubtitleFormat::WebVtt, "text/vtt", true)
    } else if let Some(stem) = file.strip_suffix(".vtt") {
        (stem, SubtitleFormat::WebVtt, "text/vtt", false)
    } else if let Some(stem) = file.strip_suffix(".ass") {
        (stem, SubtitleFormat::Ass, "text/x-ssa", false)
    } else if let Some(stem) = file.strip_suffix(".sup") {
        (stem, SubtitleFormat::Sup, "application/octet-stream", false)
    } else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let Ok(index) = stem.parse::<u32>() else { return StatusCode::NOT_FOUND.into_response() };
    if !s.decision_has_subtitle(index) {
        return StatusCode::NOT_FOUND.into_response();
    }
    match state.streaming.subtitle(&s, index, format, for_hls).await {
        Ok(path) => send_file(path, kind, &asked).await,
        Err(e) => failed(e),
    }
}

/// Small pictures for the bar: a sheet, the I-frame playlist, or the small film it points into.
async fn preview_file(
    State(state): State<AppState>,
    Path((token, file)): Path<(String, String)>,
    asked: HeaderMap,
) -> Response {
    let s = match session(&state, &token) {
        Ok(s) => s,
        Err(r) => return r.into_response(),
    };
    let (streaming, id) = (&state.streaming, s.media_file_id);
    match file.as_str() {
        "index.m3u8" => match streaming.preview_playlist(id) {
            Ok(text) => playlist(text),
            Err(e) => failed(e),
        },
        "pictures.mp4" => match streaming.preview_film(id) {
            Some(path) => send_file(path, "video/mp4", &asked).await,
            None => StatusCode::NOT_FOUND.into_response(),
        },
        _ => match sheet(streaming, id, &file).await {
            Ok(path) => send_file(path, "image/jpeg", &asked).await,
            Err(e) => failed(e),
        },
    }
}

/// A sheet by its name, `0.jpg`.
pub async fn sheet(
    streaming: &ar_stream::Streaming,
    file: i64,
    name: &str,
) -> Result<std::path::PathBuf, ar_stream::Error> {
    let number = name.strip_suffix(".jpg").and_then(|n| n.parse().ok()).ok_or(ar_stream::Error::NotFound)?;
    streaming.preview_sheet(file, number).await
}

/// An embedded MKV font attachment extracted on demand for JASSUB.
async fn font_file(
    State(state): State<AppState>,
    Path((token, file)): Path<(String, String)>,
    asked: HeaderMap,
) -> Response {
    let s = match session(&state, &token) {
        Ok(s) => s,
        Err(r) => return r.into_response(),
    };
    let kind = if file.to_ascii_lowercase().ends_with(".otf") {
        "font/otf"
    } else if file.to_ascii_lowercase().ends_with(".woff2") {
        "font/woff2"
    } else if file.to_ascii_lowercase().ends_with(".woff") {
        "font/woff"
    } else {
        "font/ttf"
    };
    match state.streaming.font(&s, &file).await {
        Ok(path) => send_file(path, kind, &asked).await,
        Err(e) => failed(e),
    }
}

/// For the home page: for each series the person watched lately, the next episode with a file
/// that they have not watched and are not in the middle of.
async fn next_up(State(state): State<AppState>, user: User) -> ApiResult<Json<Value>> {
    let allowed = crate::access::libraries_of(&state.db, &user)?;
    let finished: Vec<(i64, i64)> = {
        let conn = state.db.read()?;
        let mut stmt = conn.prepare(
            "SELECT i.title_id, i.id FROM (
                 SELECT item_id, played_at AS at FROM watch_state WHERE user_id = ?1
                 UNION ALL
                 SELECT item_id, updated_at AS at FROM play_position
                  WHERE user_id = ?1 AND duration > 0 AND position >= duration * 0.9
             ) w JOIN item i ON i.id = w.item_id
             WHERE i.kind = 'episode'
             ORDER BY w.at DESC LIMIT 300",
        )?;
        stmt.query_map([user.id], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<Vec<_>, _>>()?
    };
    let mut seen = std::collections::HashSet::new();
    let mut items = Vec::new();
    for (title_id, item_id) in finished {
        if !seen.insert(title_id) || items.len() >= 20 {
            continue;
        }
        let Some(next) = state.streaming.next_item(item_id)? else { continue };
        let conn = state.db.read()?;
        let watched: bool = conn
            .query_row("SELECT 1 FROM watch_state WHERE user_id = ?1 AND item_id = ?2", [user.id, next.item_id], |_| {
                Ok(())
            })
            .is_ok();
        let started: bool = conn
            .query_row(
                "SELECT 1 FROM play_position WHERE user_id = ?1 AND item_id = ?2 AND position >= 1",
                [user.id, next.item_id],
                |_| Ok(()),
            )
            .is_ok();
        if watched || started {
            continue;
        }
        let Ok((name, poster, library)) =
            conn.query_row("SELECT name, poster_path, library_id FROM title WHERE id = ?1", [title_id], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?, r.get::<_, Option<i64>>(2)?))
            })
        else {
            continue;
        };
        if let Some(allowed) = &allowed
            && !library.is_some_and(|l| allowed.contains(&l))
        {
            continue;
        }
        if user.child.is_some() && !crate::access::may_see_title(&state.db, &user, title_id)? {
            continue;
        }
        items.push(json!({
            "itemId": next.item_id, "titleId": title_id, "titleName": name, "posterPath": poster,
            "itemName": next.name, "seasonNumber": next.season_number, "episodeNumber": next.episode_number,
            "position": 0, "duration": null,
        }));
    }
    Ok(Json(json!({"items": items})))
}

pub(crate) fn viewer(state: &AppState, user: &User) -> ApiResult<crate::home::Viewer> {
    let now =
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    Ok(crate::home::Viewer {
        user_id: user.id,
        libraries: crate::access::libraries_of(&state.db, user)?,
        watched_share: state.settings.get_int("streaming.watched_percent").clamp(50, 100) as f64 / 100.0,
        now,
        today: crate::home::today(now),
        hidden: crate::access::hidden_libraries(&state.db, user.id)?,
        only: None,
        order: crate::access::library_order(&state.db, user.id)?,
        age: crate::access::age_sql(user),
    })
}

/// The watch-first home: every row for this person, in order, empty rows left out.
#[derive(Deserialize)]
struct HomeQuery {
    /// One library to show the home for (a left-out one too); absent or 0: all libraries.
    library: Option<i64>,
}

async fn home(State(state): State<AppState>, user: User, Query(q): Query<HomeQuery>) -> ApiResult<Json<Value>> {
    let mut v = viewer(&state, &user)?;
    if let Some(id) = q.library.filter(|id| *id > 0) {
        crate::access::ensure_library(&state.db, &user, id)?;
        v.only = Some(id);
    }
    let rows = {
        let conn = state.db.read()?;
        crate::home::rows(&conn, &v)?
    };
    Ok(Json(json!({"rows": rows})))
}

#[derive(Deserialize)]
struct PlayQuery {
    season: Option<i64>,
}

/// What a title's Play button does for this person: for a series the episode to continue or
/// start (`?season=` keeps to one season); for a film where they stopped.
async fn title_play(
    State(state): State<AppState>,
    user: User,
    Path(id): Path<i64>,
    Query(q): Query<PlayQuery>,
) -> ApiResult<Json<Value>> {
    if !crate::access::may_see_title(&state.db, &user, id)? {
        return Err(ApiError::not_found("There is no such title."));
    }
    let v = viewer(&state, &user)?;
    let play = {
        let conn = state.db.read()?;
        crate::home::series_play(&conn, &v, id, q.season)?
    };
    Ok(Json(json!({"play": play})))
}

/// Forget the person's resume point in an item ("Remove from Continue watching").
async fn clear_position(State(state): State<AppState>, user: User, Path(item_id): Path<i64>) -> ApiResult<StatusCode> {
    crate::access::ensure_item(&state.db, &user, item_id)?;
    state.streaming.clear_position(user.id, item_id)?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn ask(path: &std::path::Path, headers: &[(header::HeaderName, &str)]) -> (StatusCode, HeaderMap, Vec<u8>) {
        let mut asked = HeaderMap::new();
        for (name, value) in headers {
            asked.insert(name.clone(), value.parse().unwrap());
        }
        let (parts, body) = send_file(path.to_path_buf(), "video/iso.segment", &asked).await.into_parts();
        (parts.status, parts.headers, axum::body::to_bytes(body, 10_000).await.unwrap().to_vec())
    }

    #[tokio::test]
    async fn a_piece_is_sent_whole_or_in_the_part_asked_for() {
        let path = std::env::temp_dir().join(format!("ar-piece-{}.m4s", std::process::id()));
        let bytes: Vec<u8> = (0..1000u32).map(|n| (n % 251) as u8).collect();
        std::fs::write(&path, &bytes).unwrap();

        let (status, headers, body) = ask(&path, &[]).await;
        assert_eq!((status, body), (StatusCode::OK, bytes.clone()));
        assert_eq!(headers[header::CONTENT_TYPE], "video/iso.segment");

        let (status, headers, body) = ask(&path, &[(header::RANGE, "bytes=100-199")]).await;
        assert_eq!((status, body), (StatusCode::PARTIAL_CONTENT, bytes[100..200].to_vec()));
        assert_eq!(headers[header::CONTENT_RANGE], "bytes 100-199/1000");
        assert_eq!(headers[header::CONTENT_LENGTH], "100");
        assert_eq!(headers[header::CONTENT_TYPE], "video/iso.segment");

        let (status, headers, _) = ask(&path, &[(header::RANGE, "bytes=5000-")]).await;
        assert_eq!(status, StatusCode::RANGE_NOT_SATISFIABLE);
        assert_eq!(headers[header::CONTENT_RANGE], "bytes */1000");
        assert!(!headers.contains_key(header::CACHE_CONTROL), "a refusal is not kept");

        let (status, _, body) = ask(&path, &[(header::RANGE, "bytes=0-9"), (header::IF_RANGE, "\"old\"")]).await;
        assert_eq!((status, body.len()), (StatusCode::OK, 1000));

        std::fs::remove_file(&path).unwrap();
        assert_eq!(ask(&path, &[]).await.0, StatusCode::NOT_FOUND);
    }
}

#[cfg(test)]
mod measured_tests {
    use std::time::Duration;

    use super::*;

    /// A disk that has its part ready when it is told so.
    struct Disk(Arc<Mutex<(bool, Option<Waker>)>>);

    impl Stream for Disk {
        type Item = Result<Vec<u8>, ()>;

        fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
            let mut state = self.0.lock().unwrap();
            state.1 = Some(cx.waker().clone());
            if state.0 { Poll::Ready(Some(Ok(vec![0; 10]))) } else { Poll::Pending }
        }
    }

    #[test]
    fn a_part_that_was_read_and_is_not_asked_for_waits_for_the_line() {
        let meter = Arc::new(Meter::default());
        let disk = Arc::new(Mutex::new((false, None)));
        let mut body = Measured::new(Disk(disk.clone()), meter.clone(), None);
        let mut cx = Context::from_waker(Waker::noop());
        let pause = || std::thread::sleep(Duration::from_millis(60));
        assert!(Pin::new(&mut body).poll_next(&mut cx).is_pending());
        pause();
        // Read now, but the connection is full and comes later.
        let waker = {
            let mut state = disk.lock().unwrap();
            state.0 = true;
            state.1.take().unwrap()
        };
        waker.wake();
        let read = meter.waited(Wait::Making, Instant::now());
        pause();
        pause();
        assert!(Pin::new(&mut body).poll_next(&mut cx).is_ready());
        let (now, short) = (Instant::now(), Duration::from_millis(5));
        assert!(read >= Duration::from_millis(60) && meter.waited(Wait::Making, now) < read + short);
        assert!(meter.waited(Wait::Line, now) >= Duration::from_millis(119));
        // Nothing waits any more once the body is gone.
        drop(body);
        let line = meter.waited(Wait::Line, Instant::now());
        pause();
        assert!(meter.waited(Wait::Line, Instant::now()) <= line + short);
    }
}
