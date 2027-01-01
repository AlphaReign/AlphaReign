//! Indexer management and the releases found for an item.

use ar_indexers::same_origin;
use axum::extract::{Path, State};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::AppState;
use crate::auth::Admin;
use crate::error::ApiResult;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/indexers", get(list).post(create))
        .route("/indexers/test", post(test))
        .route("/indexers/definitions", get(definitions).post(update_definitions))
        .route("/indexers/sites", post(create_site))
        .route("/indexers/sites/test", post(test_site))
        .route("/indexers/{id}", put(update).delete(remove))
        .route("/indexers/{id}/options", put(set_options))
        .route("/indexers/{id}/site", get(site_settings).put(update_site))
        .route("/blocklist", get(blocklist))
        .route("/blocklist/clear", axum::routing::post(clear_blocklist))
        .route("/blocklist/{id}", axum::routing::delete(unblock))
        .route("/custom-formats", get(list_formats).post(create_format))
        .route("/custom-formats/explain", post(explain_name))
        .route("/custom-formats/{id}", put(update_format).delete(delete_format))
        .route("/items/{id}/releases", get(releases))
        .route("/items/{id}/search", post(search_now))
        .route("/items/{id}/releases/refresh", post(look_for_releases))
        .route("/releases/{id}/grab", post(grab_release))
}

async fn list(State(state): State<AppState>, _admin: Admin) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"indexers": state.indexers.list()?})))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct IndexerBody {
    /// `newznab` (the default) or `torznab`.
    #[serde(default = "newznab")]
    kind: String,
    name: String,
    url: String,
    #[serde(default)]
    api_key: String,
    #[serde(default = "yes")]
    enabled: bool,
    /// For a test: the saved indexer this is a change of. Its key stands in for an empty one.
    #[serde(default)]
    indexer_id: Option<i64>,
}

fn newznab() -> String {
    "newznab".into()
}

fn yes() -> bool {
    true
}

/// Set the limits of an indexer: searches a day, fewest seeders, and how long its torrents seed.
async fn set_options(
    State(state): State<AppState>,
    Admin(admin): Admin,
    Path(id): Path<i64>,
    Json(body): Json<ar_indexers::IndexerOptions>,
) -> ApiResult<Json<Value>> {
    let indexer = state.indexers.set_options(id, &body)?;
    tracing::info!(indexer = %indexer.name, by = %admin.username, "indexer limits changed");
    Ok(Json(json!({"indexer": indexer})))
}

/// The torrent sites AlphaReign has a definition for, and whether each can be used.
async fn definitions(State(state): State<AppState>, _admin: Admin) -> ApiResult<Json<Value>> {
    let list: Vec<Value> = state
        .indexers
        .definitions()
        .map(|store| store.all())
        .unwrap_or_default()
        .iter()
        .map(|d| {
            json!({
                "id": d.id,
                "name": d.name,
                "description": d.description,
                "access": d.access,
                "language": d.language,
                "login": d.login,
                "address": d.links.first(),
                "settings": d.settings,
                "unsupported": d.unsupported(),
                "warning": d.warning(),
            })
        })
        .collect();
    Ok(Json(json!({"definitions": list})))
}

/// Fetch the newest definitions from the Jackett project.
async fn update_definitions(State(state): State<AppState>, Admin(admin): Admin) -> ApiResult<Json<Value>> {
    let count = state.indexers.update_definitions().await?;
    tracing::info!(count, by = %admin.username, "site definitions fetched");
    Ok(Json(json!({"count": count})))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SiteBody {
    #[serde(default)]
    name: String,
    definition_id: String,
    /// Another address of the site than the definition's own. May be empty.
    #[serde(default)]
    url: String,
    #[serde(default)]
    config: std::collections::BTreeMap<String, String>,
    /// The saved site this is a change of. Its secrets stand in for the ones left empty.
    #[serde(default)]
    indexer_id: Option<i64>,
}

/// Try a site with what was filled in: one search must go through.
async fn test_site(State(state): State<AppState>, _admin: Admin, Json(body): Json<SiteBody>) -> ApiResult<Json<Value>> {
    if let Some(id) = body.indexer_id {
        let saved = state.indexers.list()?.into_iter().find(|i| i.id == id);
        let (saved_def, _, saved_secrets) = state.indexers.site_settings(id)?;
        let reuses_secret =
            saved_secrets.iter().any(|name| body.config.get(name).is_none_or(|value| value.trim().is_empty()));
        if reuses_secret {
            if saved_def != body.definition_id {
                return Err(crate::error::ApiError::bad_request(
                    "Enter the site's password or secret again when changing its definition.",
                ));
            }
            let new_url = body.url.trim();
            if !new_url.is_empty() {
                let matches_saved = match saved.as_ref().map(|i| i.url.trim()).filter(|u| !u.is_empty()) {
                    Some(saved_url) => same_origin(saved_url, new_url),
                    None => state
                        .indexers
                        .definitions()
                        .and_then(|store| store.get(&body.definition_id))
                        .is_some_and(|def| def.links.iter().any(|link| same_origin(link, new_url))),
                };
                if !matches_saved {
                    return Err(crate::error::ApiError::bad_request(
                        "Enter the site's password or secret again when changing its address.",
                    ));
                }
            }
        }
    }
    let found = state.indexers.test_site(&body.definition_id, &body.url, &body.config, body.indexer_id).await?;
    Ok(Json(json!({"ok": true, "found": found})))
}

async fn create_site(
    State(state): State<AppState>,
    Admin(admin): Admin,
    Json(body): Json<SiteBody>,
) -> ApiResult<Json<Value>> {
    let indexer = state.indexers.create_site(&body.name, &body.definition_id, &body.url, &body.config)?;
    tracing::info!(indexer = %indexer.name, definition = %body.definition_id, by = %admin.username, "site indexer added");
    state.publish("indexers", json!({"id": indexer.id}));
    Ok(Json(json!({"indexer": indexer})))
}

/// What is saved for a site, without its secrets, for the form that changes it.
async fn site_settings(State(state): State<AppState>, _admin: Admin, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    let (definition_id, config, secrets) = state.indexers.site_settings(id)?;
    Ok(Json(json!({"definitionId": definition_id, "config": config, "savedSecrets": secrets})))
}

async fn update_site(
    State(state): State<AppState>,
    Admin(admin): Admin,
    Path(id): Path<i64>,
    Json(body): Json<SiteBody>,
) -> ApiResult<Json<Value>> {
    let indexer = state.indexers.update_site(id, &body.name, &body.url, &body.config)?;
    tracing::info!(indexer = %indexer.name, by = %admin.username, "site indexer changed");
    state.publish("indexers", json!({"id": indexer.id}));
    Ok(Json(json!({"indexer": indexer})))
}

/// Check an address and key before saving them.
async fn test(State(state): State<AppState>, _admin: Admin, Json(body): Json<IndexerBody>) -> ApiResult<Json<Value>> {
    let saved = match body.indexer_id.filter(|_| body.api_key.trim().is_empty()) {
        Some(id) => {
            let key = state.indexers.saved_key(id)?;
            // An indexer with no key, such as nyaa.si, has nothing that could go astray.
            if !key.is_empty()
                && let Some(existing) = state.indexers.list()?.into_iter().find(|i| i.id == id)
                && !same_origin(&existing.url, &body.url)
            {
                return Err(crate::error::ApiError::bad_request(
                    "Enter the API key again when changing the indexer's address.",
                ));
            }
            key
        }
        None => String::new(),
    };
    let key = if body.api_key.trim().is_empty() { &saved } else { &body.api_key };
    state.indexers.test(&body.kind, &body.url, key, body.indexer_id).await?;
    Ok(Json(json!({"ok": true})))
}

async fn create(
    State(state): State<AppState>,
    Admin(admin): Admin,
    Json(body): Json<IndexerBody>,
) -> ApiResult<Json<Value>> {
    let indexer = state.indexers.create(&body.kind, &body.name, &body.url, &body.api_key)?;
    tracing::info!(indexer = %indexer.name, by = %admin.username, "indexer added");
    state.publish("indexers", json!({"id": indexer.id}));
    Ok(Json(json!({"indexer": indexer})))
}

async fn update(
    State(state): State<AppState>,
    Admin(admin): Admin,
    Path(id): Path<i64>,
    Json(body): Json<IndexerBody>,
) -> ApiResult<Json<Value>> {
    let indexer = state.indexers.update(id, &body.name, &body.url, Some(&body.api_key), body.enabled)?;
    tracing::info!(indexer = %indexer.name, by = %admin.username, "indexer changed");
    state.publish("indexers", json!({"id": id}));
    Ok(Json(json!({"indexer": indexer})))
}

async fn remove(State(state): State<AppState>, Admin(admin): Admin, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    state.indexers.delete(id)?;
    tracing::info!(indexer = id, by = %admin.username, "indexer removed");
    state.publish("indexers", json!({"id": id}));
    Ok(Json(json!({"ok": true})))
}

/// Every release found for an item, with the reason when one was rejected.
async fn releases(State(state): State<AppState>, _admin: Admin, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"releases": state.indexers.releases(id)?})))
}

/// Queue a search for an item right now, ahead of its retry schedule.
async fn search_now(State(state): State<AppState>, _admin: Admin, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    let searching = state.lifecycle.want_item(id)?;
    let job = state
        .jobs
        .enqueue(ar_lifecycle::JOB_SEARCH_ITEM, json!({"itemId": id, "byHand": true}), 20)
        .map_err(crate::error::ApiError::from)?;
    if searching {
        state.publish("titles", json!({}));
    }
    // 0: it has a file or a download already.
    Ok(Json(json!({"jobId": job, "searching": i64::from(searching)})))
}

/// Ask the indexers now and return what they have, without grabbing anything.
async fn look_for_releases(
    State(state): State<AppState>,
    _admin: Admin,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    state.lifecycle.item_state(id)?;
    let found = state.indexers.search_only(id).await?;
    Ok(Json(json!({"found": found, "releases": state.indexers.releases(id)?})))
}

/// Download one release chosen by hand.
async fn grab_release(
    State(state): State<AppState>,
    Admin(admin): Admin,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    let outcome = state.indexers.grab_release(id)?;
    tracing::info!(release = id, by = %admin.username, "release grabbed by hand");
    state.publish("titles", json!({}));
    state.publish("downloads", json!({}));
    Ok(Json(json!({"outcome": outcome})))
}

async fn list_formats(State(state): State<AppState>, _admin: Admin) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"customFormats": state.indexers.custom_formats()?})))
}

async fn create_format(
    State(state): State<AppState>,
    Admin(admin): Admin,
    Json(body): Json<ar_indexers::CustomFormat>,
) -> ApiResult<Json<Value>> {
    let format = state.indexers.save_custom_format(None, &body)?;
    tracing::info!(format = %format.name, by = %admin.username, "custom format created");
    state.publish("custom-formats", json!({"id": format.id}));
    Ok(Json(json!({"customFormat": format})))
}

async fn update_format(
    State(state): State<AppState>,
    Admin(admin): Admin,
    Path(id): Path<i64>,
    Json(body): Json<ar_indexers::CustomFormat>,
) -> ApiResult<Json<Value>> {
    let format = state.indexers.save_custom_format(Some(id), &body)?;
    tracing::info!(format = %format.name, by = %admin.username, "custom format changed");
    state.publish("custom-formats", json!({"id": id}));
    Ok(Json(json!({"customFormat": format})))
}

async fn delete_format(
    State(state): State<AppState>,
    Admin(admin): Admin,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    state.indexers.delete_custom_format(id)?;
    tracing::info!(format = id, by = %admin.username, "custom format removed");
    state.publish("custom-formats", json!({"id": id}));
    Ok(Json(json!({"ok": true})))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExplainBody {
    name: String,
    #[serde(default)]
    size_gb: Option<f64>,
}

/// What AlphaReign reads from a release name and which custom formats it matches.
async fn explain_name(
    State(state): State<AppState>,
    _admin: Admin,
    Json(body): Json<ExplainBody>,
) -> ApiResult<Json<Value>> {
    let bytes = body.size_gb.map(|gb| (gb.max(0.0) * 1_073_741_824.0) as i64).unwrap_or(0);
    Ok(Json(state.indexers.explain_name(body.name.trim(), bytes)?))
}

async fn blocklist(State(state): State<AppState>, _admin: Admin) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"blocklist": state.indexers.blocklist(200)?})))
}

/// Take chosen entries, entries of one kind or reason, or all of them off the blocklist.
async fn clear_blocklist(
    State(state): State<AppState>,
    Admin(admin): Admin,
    Json(choice): Json<ar_indexers::BlocklistChoice>,
) -> ApiResult<Json<Value>> {
    let removed = state.indexers.clear_blocklist(&choice)?;
    tracing::info!(removed, by = %admin.username, "releases taken off the blocklist");
    state.publish("blocklist", json!({}));
    Ok(Json(json!({"removed": removed})))
}

/// Take a release off the blocklist so it may be tried again.
async fn unblock(State(state): State<AppState>, Admin(admin): Admin, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    state.indexers.unblock(id)?;
    tracing::info!(entry = id, by = %admin.username, "release taken off the blocklist");
    state.publish("blocklist", json!({"id": id}));
    Ok(Json(json!({"ok": true})))
}
