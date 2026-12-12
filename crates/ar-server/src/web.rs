//! Serves the front end that is compiled into the binary.

use axum::body::Body;
use axum::http::{StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use rust_embed::Embed;

#[derive(Embed)]
#[folder = "../../web/dist"]
struct Assets;

pub async fn serve(uri: Uri) -> Response {
    let path = uri.path().trim_start_matches('/');
    if path.starts_with("api/") {
        return crate::error::ApiError::not_found("There is no such API endpoint.").into_response();
    }
    if let Some(file) = Assets::get(path) {
        return asset(path, file);
    }
    // Any other path is a page inside the single-page app.
    match Assets::get("index.html") {
        Some(file) => asset("index.html", file),
        None => (StatusCode::NOT_FOUND, "The front end is missing from this build.").into_response(),
    }
}

fn asset(path: &str, file: rust_embed::EmbeddedFile) -> Response {
    let mime = mime_guess::from_path(path).first_or_octet_stream();
    // Vite puts a content hash in asset file names, so those can be cached for good.
    let cache = if path.starts_with("assets/") { "public, max-age=31536000, immutable" } else { "no-cache" };
    Response::builder()
        .header(header::CONTENT_TYPE, mime.as_ref())
        .header(header::CACHE_CONTROL, cache)
        .body(Body::from(file.data.into_owned()))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

/// "0.2.0-pre.3 abc1234": the version and commit the embedded web app was built from, from its
/// `<meta name="alphareign-build">`. `None` for a page built without one.
pub fn build_stamp() -> Option<String> {
    let page = Assets::get("index.html")?;
    stamp_of(&String::from_utf8_lossy(&page.data))
}

fn stamp_of(page: &str) -> Option<String> {
    let at = page.find(r#"name="alphareign-build""#)?;
    let tag_start = page[..at].rfind('<')?;
    let tag = &page[tag_start..tag_start + page[tag_start..].find('>')?];
    let content = tag.split(r#"content=""#).nth(1)?.split('"').next()?;
    Some(content.trim().to_string()).filter(|c| !c.is_empty())
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_build_stamp_is_read_from_the_page() {
        let page =
            r#"<head><meta charset="UTF-8" /><meta name="alphareign-build" content="0.2.0-pre.3 abc1234"></head>"#;
        assert_eq!(super::stamp_of(page).as_deref(), Some("0.2.0-pre.3 abc1234"));
        assert_eq!(super::stamp_of("<head></head>"), None);
    }
}
