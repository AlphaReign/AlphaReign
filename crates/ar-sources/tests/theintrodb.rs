//! TheIntroDB against a stand-in that answers in the shape of its API (version 4).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ar_sources::theintrodb::{Answer, Part, TheIntroDb};
use axum::extract::Query;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::get;
use axum::{Json, Router};
use serde_json::json;

#[tokio::test]
async fn it_is_asked_with_numbers_only_and_its_answer_is_read() {
    let seen: Arc<Mutex<Vec<HashMap<String, String>>>> = Arc::default();
    let noted = seen.clone();
    let app = Router::new().route(
        "/v4/media",
        get(move |Query(q): Query<HashMap<String, String>>| {
            noted.lock().unwrap().push(q.clone());
            async move {
                match q["tmdb_id"].as_str() {
                    "11" => Json(json!({
                        "tvdb_id": 5, "type": "tv",
                        "intro": [{"start_ms": 61_000, "end_ms": 150_500}],
                        "recap": [{"start_ms": null, "end_ms": 60_000}],
                        "credits": [{"start_ms": 1_300_000, "end_ms": null}, {"start_ms": 1_900_000, "end_ms": 2_000_000}]
                    }))
                    .into_response(),
                    "12" => (StatusCode::NOT_FOUND, Json(json!({"error": "nothing"}))).into_response(),
                    "13" => (StatusCode::TOO_MANY_REQUESTS, [("Retry-After", "120")], "").into_response(),
                    "14" => (StatusCode::BAD_GATEWAY, "").into_response(),
                    _ => "no JSON".into_response(),
                }
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/v4/", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let service = TheIntroDb::with_base(&base);
    let part = |kind, start, end| Part { kind, start, end };
    // The second credits are of a longer cut.
    let parts = vec![part("recap", 0.0, 60.0), part("intro", 61.0, 150.5), part("credits", 1300.0, 1400.0)];
    assert_eq!(service.parts(11, Some((2, 3)), 1400.0).await.unwrap(), Answer::Parts(parts));
    assert_eq!(service.parts(12, None, 6000.0).await.unwrap(), Answer::Parts(vec![]));
    assert_eq!(service.parts(13, None, 6000.0).await.unwrap(), Answer::Later(Duration::from_secs(120)));
    assert!(service.parts(14, None, 6000.0).await.unwrap_err().to_string().contains("502"));
    let error = service.parts(15, None, 6000.0).await.unwrap_err().to_string();
    assert!(error.contains("cannot read") && !error.contains("127.0.0.1"), "{error}");
    let asked = seen.lock().unwrap()[0].clone();
    let mut names: Vec<_> = asked.iter().map(|(k, v)| format!("{k}={v}")).collect();
    names.sort();
    assert_eq!(names, ["duration_ms=1400000", "episode=3", "season=2", "tmdb_id=11"]);
}
