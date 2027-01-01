//! One error shape for every API response: `{"error": {"code", "message"}}`.

use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::json;

#[derive(Debug)]
pub struct ApiError {
    pub status: StatusCode,
    pub code: &'static str,
    pub message: String,
}

impl ApiError {
    pub fn new(status: StatusCode, code: &'static str, message: impl Into<String>) -> Self {
        Self { status, code, message: message.into() }
    }
    pub fn bad_request(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, "bad_request", message)
    }
    pub fn unauthorized() -> Self {
        Self::new(StatusCode::UNAUTHORIZED, "unauthorized", "Sign in to continue.")
    }
    pub fn forbidden() -> Self {
        Self::new(StatusCode::FORBIDDEN, "forbidden", "Only an admin can do this.")
    }
    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(StatusCode::NOT_FOUND, "not_found", message)
    }
    pub fn conflict(message: impl Into<String>) -> Self {
        Self::new(StatusCode::CONFLICT, "conflict", message)
    }
    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, "internal", message)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.status, Json(json!({"error": {"code": self.code, "message": self.message}}))).into_response()
    }
}

impl From<ar_db::DbError> for ApiError {
    fn from(e: ar_db::DbError) -> Self {
        match e {
            ar_db::DbError::UnknownSetting(key) => Self::not_found(format!("There is no setting named `{key}`.")),
            ar_db::DbError::InvalidSetting { key, reason } => {
                let label =
                    ar_db::settings::definitions().iter().find(|d| d.key == key).map_or(key.as_str(), |d| d.label);
                Self::bad_request(format!("{label} {reason}."))
            }
            other => {
                tracing::error!(error = %other, "database error in a request");
                Self::new(StatusCode::INTERNAL_SERVER_ERROR, "internal", "Something went wrong on the server.")
            }
        }
    }
}

impl From<ar_db::rusqlite::Error> for ApiError {
    fn from(e: ar_db::rusqlite::Error) -> Self {
        ar_db::DbError::from(e).into()
    }
}

impl From<ar_catalog::CatalogError> for ApiError {
    fn from(e: ar_catalog::CatalogError) -> Self {
        use ar_catalog::CatalogError as E;
        match e {
            E::Db(inner) => inner.into(),
            E::Sqlite(inner) => inner.into(),
            E::Invalid(message) => Self::bad_request(message),
            E::NotFound(what) => Self::not_found(format!("{what} was not found.")),
            E::NotConfigured(why) => {
                Self::new(StatusCode::CONFLICT, "not_configured", format!("The metadata source is not ready: {why}."))
            }
            E::Upstream(why) => Self::new(
                StatusCode::BAD_GATEWAY,
                "upstream",
                format!("The metadata source could not be reached: {why}."),
            ),
            E::Io(inner) => {
                tracing::error!(error = %inner, "file error in a request");
                Self::new(StatusCode::INTERNAL_SERVER_ERROR, "internal", "Something went wrong on the server.")
            }
        }
    }
}

impl From<ar_lifecycle::LifecycleError> for ApiError {
    fn from(e: ar_lifecycle::LifecycleError) -> Self {
        use ar_lifecycle::LifecycleError as E;
        match e {
            E::Db(inner) => inner.into(),
            E::Sqlite(inner) => inner.into(),
            E::Catalog(inner) => inner.into(),
            E::Invalid(message) => Self::bad_request(message),
            E::NotFound(what) => Self::not_found(format!("{what} was not found.")),
            E::LimitReached(message) => Self::new(StatusCode::CONFLICT, "limit_reached", message),
            E::BadTransition { from, to } => {
                Self::conflict(format!("That cannot be done now: the item is {from} and cannot become {to}."))
            }
        }
    }
}

impl From<ar_indexers::IndexerError> for ApiError {
    fn from(e: ar_indexers::IndexerError) -> Self {
        use ar_indexers::IndexerError as E;
        match e {
            E::Db(inner) => inner.into(),
            E::Sqlite(inner) => inner.into(),
            E::Catalog(inner) => inner.into(),
            E::Lifecycle(inner) => inner.into(),
            E::Invalid(message) => Self::bad_request(message),
            E::NotFound(what) => Self::not_found(format!("{what} was not found.")),
            other @ (E::Unreachable(_) | E::Refused(_) | E::LimitReached(_) | E::BadAnswer(_)) => {
                let mut message = other.to_string();
                if let Some(first) = message.get_mut(..1) {
                    first.make_ascii_uppercase();
                }
                Self::new(StatusCode::BAD_GATEWAY, "upstream", format!("{message}."))
            }
        }
    }
}

impl From<ar_usenet::UsenetError> for ApiError {
    fn from(e: ar_usenet::UsenetError) -> Self {
        use ar_usenet::UsenetError as E;
        match e {
            E::Db(inner) => inner.into(),
            E::Sqlite(inner) => inner.into(),
            E::Invalid(message) => Self::bad_request(message),
            E::NotFound(what) => Self::not_found(format!("{what} was not found.")),
            E::Server(why) => {
                Self::new(StatusCode::BAD_GATEWAY, "upstream", format!("The server could not be used: {why}."))
            }
            other => {
                let mut message = other.to_string();
                if let Some(first) = message.get_mut(..1) {
                    first.make_ascii_uppercase();
                }
                Self::conflict(format!("{message}."))
            }
        }
    }
}

impl From<ar_torrent::TorrentError> for ApiError {
    fn from(e: ar_torrent::TorrentError) -> Self {
        use ar_torrent::TorrentError as E;
        match e {
            E::Db(inner) => inner.into(),
            E::Sqlite(inner) => inner.into(),
            E::NotFound(what) => Self::not_found(format!("{what} was not found.")),
            other => {
                let mut message = other.to_string();
                if let Some(first) = message.get_mut(..1) {
                    first.make_ascii_uppercase();
                }
                Self::conflict(format!("{message}."))
            }
        }
    }
}

impl From<ar_mediaservers::MediaServerError> for ApiError {
    fn from(e: ar_mediaservers::MediaServerError) -> Self {
        use ar_mediaservers::MediaServerError as E;
        match e {
            E::Db(inner) => inner.into(),
            E::Sqlite(inner) => inner.into(),
            E::Lifecycle(inner) => inner.into(),
            E::Invalid(message) => Self::bad_request(message),
            E::NotFound(what) => Self::not_found(format!("{what} was not found.")),
            other => {
                let mut message = other.to_string();
                if let Some(first) = message.get_mut(..1) {
                    first.make_ascii_uppercase();
                }
                Self::new(StatusCode::BAD_GATEWAY, "upstream", format!("{message}."))
            }
        }
    }
}

impl From<ar_takeover::TakeoverError> for ApiError {
    fn from(e: ar_takeover::TakeoverError) -> Self {
        use ar_takeover::TakeoverError as E;
        match e {
            E::Db(inner) => inner.into(),
            E::Sqlite(inner) => inner.into(),
            E::Catalog(inner) => inner.into(),
            E::Lifecycle(inner) => inner.into(),
            E::Source(inner) => inner.into(),
            E::Server(inner) => inner.into(),
            E::Indexer(inner) => inner.into(),
            E::Rule(inner) => inner.into(),
            E::NotFound(what) => Self::not_found(format!("{what} was not found.")),
            other @ (E::Invalid(_) | E::Stopped(_) | E::ByHand | E::BrokenOff | E::Import(_)) => {
                Self::bad_request(other.to_string())
            }
        }
    }
}

impl From<ar_sources::SourceError> for ApiError {
    fn from(e: ar_sources::SourceError) -> Self {
        use ar_sources::SourceError as E;
        match e {
            E::Db(inner) => inner.into(),
            E::Sqlite(inner) => inner.into(),
            E::Catalog(inner) => inner.into(),
            E::Lifecycle(inner) => inner.into(),
            E::Invalid(message) => Self::bad_request(message),
            E::NotFound(what) => Self::not_found(format!("{what} was not found.")),
            other @ (E::Unreachable(_) | E::Refused(_) | E::BadAnswer(_)) => {
                let mut message = other.to_string();
                if let Some(first) = message.get_mut(..1) {
                    first.make_ascii_uppercase();
                }
                Self::new(StatusCode::BAD_GATEWAY, "upstream", format!("{message}."))
            }
        }
    }
}

pub type ApiResult<T> = Result<T, ApiError>;
