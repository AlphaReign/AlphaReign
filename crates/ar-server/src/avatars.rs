//! A person's picture: uploaded, or one of the ready-made ones. What is uploaded is decoded, cut
//! square, made small and encoded anew, so nothing of the file (the place it was taken, other data
//! in it) is kept.

use ar_db::rusqlite::{OptionalExtension, params};
use ar_db::{Db, now};
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, put};
use axum::{Json, Router};
use serde_json::{Value, json};

use crate::AppState;
use crate::auth::User;
use crate::error::{ApiError, ApiResult};

/// The side of a stored picture.
const SIDE: u32 = 256;
const LARGEST_FILE: usize = 10 * 1024 * 1024;
/// A small file can hold a picture that fills the memory: a side longer than this is refused before
/// it is decoded.
const LONGEST_SIDE: u32 = 12_000;
const MOST_MEMORY: u64 = 256 * 1024 * 1024;

macro_rules! ready {
    ($($name:literal),*) => { &[$(($name, include_bytes!(concat!("../assets/avatars/", $name, ".jpg")))),*] };
}
const READY: &[(&str, &[u8])] =
    ready!("cat", "dog", "bear", "fox", "panda", "rabbit", "frog", "owl", "robot", "ghost", "penguin", "dragon");

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/avatars/ready", get(ready))
        .route("/avatars/{id}", get(picture))
        .route("/auth/avatar", put(set).delete(clear).layer(DefaultBodyLimit::max(LARGEST_FILE)))
}

/// What the answers say about a picture: null without one.
pub fn shape(id: Option<&str>) -> Value {
    id.map_or(Value::Null, |id| json!({"id": id, "url": format!("/api/v1/avatars/{id}")}))
}

pub fn is_ready(name: &str) -> bool {
    READY.iter().any(|(known, _)| *known == name)
}

pub fn of(db: &Db, user_id: i64) -> ApiResult<Value> {
    let id: Option<String> =
        db.read()?.query_row("SELECT avatar FROM user WHERE id = ?1", [user_id], |r| r.get(0)).optional()?.flatten();
    Ok(shape(id.as_deref()))
}

async fn ready(_user: User) -> Json<Value> {
    Json(json!({"avatars": READY.iter().map(|(name, _)| shape(Some(name))).collect::<Vec<_>>()}))
}

async fn picture(State(state): State<AppState>, _user: User, Path(id): Path<String>) -> ApiResult<Response> {
    let bytes = match READY.iter().find(|(name, _)| *name == id) {
        Some((_, bytes)) => bytes.to_vec(),
        None => state
            .db
            .read()?
            .query_row("SELECT jpeg FROM avatar WHERE id = ?1", [&id], |r| r.get::<_, Vec<u8>>(0))
            .optional()?
            .ok_or_else(|| ApiError::not_found("There is no such picture."))?,
    };
    let headers =
        [(header::CONTENT_TYPE, "image/jpeg"), (header::CACHE_CONTROL, "private, max-age=31536000, immutable")];
    Ok((headers, bytes).into_response())
}

/// Decode, turn upright, cut the middle square and encode as a small JPEG.
fn small_square(bytes: &[u8]) -> Result<Vec<u8>, image::ImageError> {
    use image::{DynamicImage, ImageDecoder, ImageReader, Limits, Rgba, RgbaImage, imageops};
    let mut reader = ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format()?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(LONGEST_SIDE);
    limits.max_image_height = Some(LONGEST_SIDE);
    limits.max_alloc = Some(MOST_MEMORY);
    reader.limits(limits);
    let mut decoder = reader.into_decoder()?;
    // A phone stores a picture lying down and says how to turn it.
    let turned = decoder.orientation()?;
    let picture = DynamicImage::from_decoder(decoder)?;
    // Cut and made small before it is turned: less to turn.
    let side = picture.width().min(picture.height());
    let (x, y) = ((picture.width() - side) / 2, (picture.height() - side) / 2);
    let mut small = picture.crop_imm(x, y, side, side).resize_exact(SIDE, SIDE, imageops::FilterType::Triangle);
    small.apply_orientation(turned);
    // JPEG has nothing see-through.
    let mut flat = RgbaImage::from_pixel(SIDE, SIDE, Rgba([39, 39, 42, 255]));
    imageops::overlay(&mut flat, &small.to_rgba8(), 0, 0);
    let mut out = Vec::new();
    let encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 85);
    DynamicImage::ImageRgba8(flat).to_rgb8().write_with_encoder(encoder)?;
    Ok(out)
}

fn changed(state: &AppState, user: &User) -> ApiResult<Json<Value>> {
    state.publish("users", json!({}));
    Ok(Json(json!({"avatar": of(&state.db, user.id)?})))
}

/// A picture as the body, or `{"ready": "cat"}`.
async fn set(State(state): State<AppState>, user: User, headers: HeaderMap, body: Bytes) -> ApiResult<Json<Value>> {
    let kind = headers.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("");
    if kind.starts_with("application/json") {
        let asked: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
        let name = asked["ready"].as_str().unwrap_or_default();
        if !is_ready(name) {
            return Err(ApiError::bad_request("There is no such ready-made picture."));
        }
        store(&state.db, user.id, Some(name), None)?;
        return changed(&state, &user);
    }
    // One at a time: a large photo takes a few hundred megabytes while it is decoded.
    static ONE: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
    let _turn = ONE.acquire().await;
    let made = tokio::task::spawn_blocking(move || small_square(&body)).await;
    let jpeg = match made {
        Ok(Ok(jpeg)) => jpeg,
        Ok(Err(e)) => {
            tracing::debug!(error = %e, "an uploaded picture cannot be read");
            return Err(ApiError::new(
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "not_a_picture",
                "That picture cannot be read. Use a JPEG, PNG or WebP picture.",
            ));
        }
        Err(_) => {
            return Err(ApiError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal",
                "The picture could not be made ready.",
            ));
        }
    };
    let id = hex::encode(rand::random::<[u8; 16]>());
    store(&state.db, user.id, Some(&id), Some(&jpeg))?;
    changed(&state, &user)
}

async fn clear(State(state): State<AppState>, user: User) -> ApiResult<Json<Value>> {
    store(&state.db, user.id, None, None)?;
    changed(&state, &user)
}

/// Set the picture and forget the one uploaded before.
fn store(db: &Db, user_id: i64, id: Option<&str>, jpeg: Option<&[u8]>) -> ApiResult<()> {
    let mut conn = db.write();
    let tx = conn.transaction()?;
    tx.execute("DELETE FROM avatar WHERE user_id = ?1", [user_id])?;
    if let (Some(id), Some(jpeg)) = (id, jpeg) {
        tx.execute(
            "INSERT INTO avatar (id, user_id, jpeg, created_at) VALUES (?1, ?2, ?3, ?4)",
            params![id, user_id, jpeg, now()],
        )?;
    }
    tx.execute("UPDATE user SET avatar = ?1 WHERE id = ?2", params![id, user_id])?;
    tx.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{DynamicImage, ImageFormat, Rgb, RgbImage};

    fn encoded(picture: DynamicImage, format: ImageFormat) -> Vec<u8> {
        let mut out = std::io::Cursor::new(Vec::new());
        picture.write_to(&mut out, format).unwrap();
        out.into_inner()
    }

    /// A wide picture: the left half red, the right half blue, with a red and a blue part in the
    /// middle square too.
    fn wide() -> DynamicImage {
        let half = |x, _| if x < 400 { Rgb([220, 20, 20]) } else { Rgb([20, 20, 220]) };
        DynamicImage::ImageRgb8(RgbImage::from_fn(800, 300, half))
    }

    /// The same as a JPEG with an Exif block that says "turn it a quarter to the right" and holds a text.
    fn from_a_phone() -> Vec<u8> {
        let plain = encoded(wide(), ImageFormat::Jpeg);
        let mut exif = b"Exif\0\0MM\0\x2a\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0\x06\0\0\0\0\0\0".to_vec();
        exif.extend(b"SECRET PLACE");
        let mut out = plain[..2].to_vec();
        out.extend([0xFF, 0xE1]);
        out.extend((exif.len() as u16 + 2).to_be_bytes());
        out.extend(exif);
        out.extend(&plain[2..]);
        out
    }

    #[test]
    fn a_picture_becomes_a_small_square_without_what_came_with_it() {
        for format in [ImageFormat::Jpeg, ImageFormat::Png, ImageFormat::WebP] {
            let made = small_square(&encoded(wide(), format)).unwrap();
            let back = image::load_from_memory(&made).unwrap().to_rgb8();
            assert_eq!(back.dimensions(), (SIDE, SIDE), "{format:?}");
            assert!(back.get_pixel(20, 128)[0] > 150 && back.get_pixel(235, 128)[2] > 150, "{format:?}");
        }
        let phone = from_a_phone();
        assert!(phone.windows(6).any(|w| w == b"SECRET"));
        let made = small_square(&phone).unwrap();
        assert!(!made.windows(6).any(|w| w == b"SECRET") && !made.windows(4).any(|w| w == b"Exif"));
        // Turned a quarter to the right, what was left is at the top.
        let back = image::load_from_memory(&made).unwrap().to_rgb8();
        assert!(back.get_pixel(128, 20)[0] > 150 && back.get_pixel(128, 235)[2] > 150);
    }

    #[test]
    fn what_is_no_picture_or_too_large_is_refused() {
        assert!(small_square(b"<svg onload=alert(1)>").is_err());
        assert!(small_square(&[]).is_err());
        let huge = encoded(DynamicImage::new_luma8(LONGEST_SIDE + 1, 2), ImageFormat::Png);
        assert!(small_square(&huge).is_err());
    }

    #[test]
    fn the_ready_made_ones_are_pictures() {
        for (name, bytes) in READY {
            let picture = image::load_from_memory(bytes).unwrap();
            assert_eq!((picture.width(), picture.height()), (SIDE, SIDE), "{name}");
        }
    }
}
