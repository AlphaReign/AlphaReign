//! The subtitles and the sound chosen for a show: who may choose, what is kept, and the settings.

use serde_json::{Value, json};

use super::Server;

#[tokio::test]
async fn a_choice_is_kept_for_each_profile_and_only_for_titles_it_may_see() {
    let server = Server::start().await;
    server.admin().await;
    // In the profile of a child: title 1 is for it, 4 is in another library.
    let (child, _) = server.child("sam").await;
    let other = server.person("alex").await;
    let english = json!({"language": "eng", "kind": "full", "title": null});
    let (status, kept) = server.call(&child, "PUT", "/play/titles/1/choice", json!({"subtitle": english})).await;
    assert_eq!((status, &kept["choice"]["subtitle"], &kept["remember"]), (200, &english, &json!(true)), "{kept}");
    assert_eq!(server.call(&child, "PUT", "/play/titles/4/choice", json!({"subtitle": "off"})).await.0, 404);
    assert_eq!(server.get(&child, "/play/choices").await["choices"][0]["titleId"], 1);
    assert_eq!(server.get(&other, "/play/choices").await, json!({"remember": true, "choices": []}));

    // Only what is named changes; null forgets, and with nothing left the title is gone from the list.
    let sound = json!({"audio": {"language": "jpn"}});
    let (_, kept) = server.call(&child, "PUT", "/play/titles/1/choice", sound).await;
    assert_eq!((&kept["choice"]["subtitle"], &kept["choice"]["audio"]["kind"]), (&english, &json!("main")));
    let (_, kept) = server.call(&child, "PUT", "/play/titles/1/choice", json!({"subtitle": "off"})).await;
    assert_eq!(kept["choice"]["subtitle"], "off");
    server.call(&child, "PUT", "/play/titles/1/choice", json!({"subtitle": null, "audio": null})).await;
    assert_eq!(server.get(&child, "/play/choices").await["choices"], json!([]));
    for wrong in [json!({"subtitle": "on"}), json!({"subtitle": {"kind": "loud"}}), json!({"audio": "off"})] {
        assert_eq!(server.call(&child, "PUT", "/play/titles/1/choice", wrong.clone()).await.0, 400, "{wrong}");
    }
}

#[tokio::test]
async fn the_settings_for_tracks_change_one_by_one() {
    let server = Server::start().await;
    let admin = server.admin().await;
    let set = async |tracks: Value| server.put(&admin, "/auth/preferences", json!({"tracks": tracks})).await;
    let all = set(json!({"subtitle": {"language": "eng", "kind": "hearing_impaired"}, "remember": false})).await;
    assert_eq!(all["preferences"]["tracks"]["subtitle"]["kind"], "hearing_impaired");
    let all = set(json!({"audio": {"language": "jpn"}})).await;
    assert_eq!(all["preferences"]["tracks"]["remember"], false);
    // Switched off: nothing is kept, and the client is told.
    server.own(&[1]);
    let (status, kept) = server.call(&admin, "PUT", "/play/titles/1/choice", json!({"subtitle": "off"})).await;
    assert_eq!((status, &kept["choice"]["subtitle"], &kept["remember"]), (200, &Value::Null, &json!(false)));
    let all = set(json!({"audio": null, "remember": true})).await;
    assert_eq!(all["preferences"]["tracks"].as_object().unwrap().keys().collect::<Vec<_>>(), ["remember", "subtitle"]);
    for wrong in [json!({"remember": "yes"}), json!({"subtitle": "maybe"}), json!({"colour": 1})] {
        let (status, _) = server.call(&admin, "PUT", "/auth/preferences", json!({"tracks": wrong})).await;
        assert_eq!(status, 400, "{wrong}");
    }
}
