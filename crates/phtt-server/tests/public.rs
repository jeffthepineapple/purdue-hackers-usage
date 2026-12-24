mod common;

use std::collections::HashMap;
use std::time::Duration;

use common::mock_upstream::MockUpstream;
use common::{now_ms, TestServer};
use reqwest::{Method, StatusCode};
use serde_json::{json, Value};

fn today() -> String {
    chrono::DateTime::from_timestamp_millis(now_ms())
        .unwrap()
        .date_naive()
        .to_string()
}

async fn public_get(s: &TestServer, path: &str) -> Value {
    let res = s.req(Method::GET, path).send().await.unwrap();
    assert_eq!(res.status(), StatusCode::OK, "GET {path}");
    res.json().await.unwrap()
}

/// Polls `check` against `path` until it passes or five seconds pass.
async fn eventually(s: &TestServer, path: &str, check: impl Fn(&Value) -> bool) -> Value {
    for _ in 0..50 {
        let body = public_get(s, path).await;
        if check(&body) {
            return body;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("condition never held for {path}");
}

async fn patch_me(s: &TestServer, cookie: &str, body: Value) -> reqwest::Response {
    s.session(Method::PATCH, "/api/me", cookie)
        .json(&body)
        .send()
        .await
        .unwrap()
}

async fn opt_in(s: &TestServer, sub: &str) -> (String, common::Paired) {
    let cookie = s.login(sub).await;
    let res = patch_me(s, &cookie, json!({ "public": true, "handle": sub })).await;
    assert_eq!(res.status(), StatusCode::OK);
    (cookie, s.pair(sub).await)
}

fn usage(event_id: &str, input: i64) -> Value {
    json!({ "records": [{ "event_id": event_id, "ts_ms": now_ms(), "agent": "codex", "model": "gpt-5.5", "input": input }] })
}

#[tokio::test]
async fn live_board_names_only_opted_in_users_and_floors_times() {
    let s = TestServer::start().await;
    let (cookie, ada) = opt_in(&s, "ada").await;
    let me: Value = s
        .session(Method::GET, "/api/me", &cookie)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        me["user"]["picture"],
        "https://id.purduehackers.com/avatar/test.svg"
    );
    let hidden = s.login("hidden").await;
    let hidden_dev = s.pair("hidden").await;
    s.ingest(&ada.token, usage("a1", 1000)).await;
    s.ingest(&hidden_dev.token, usage("h1", 9_999_000)).await;
    let _ = hidden;

    let live = public_get(&s, "/api/public/live").await;
    assert_eq!(live["active_users"], 1);
    assert_eq!(live["tokens"], 1000);
    assert_eq!(live["users"][0]["handle"], "ada");
    assert_eq!(live["users"][0]["model"], "gpt-5.5");
    assert_eq!(live["users"][0]["total"], 1000);
    let feed = live["feed"].as_array().unwrap();
    assert_eq!(feed.len(), 1);
    assert_eq!(feed[0]["kind"], "tokens");
    for ms in [
        feed[0]["at_ms"].as_i64().unwrap(),
        live["users"][0]["last_ms"].as_i64().unwrap(),
    ] {
        assert_eq!(ms % 60_000, 0, "times are floored to the minute");
    }
    assert!(!live.to_string().contains("hidden"));

    let leaderboard = public_get(&s, "/api/leaderboard?range=7d").await;
    assert_eq!(
        leaderboard["entries"][0]["picture"],
        "https://id.purduehackers.com/avatar/test.svg"
    );

    let summary = public_get(&s, "/api/public/summary?range=7d").await;
    assert_eq!(summary["participants"], 2);
    assert_eq!(summary["totals"]["input"], 9_999_000 + 1000);
    assert_eq!(summary["by_model"][0]["model"], "gpt-5.5");
    assert_eq!(summary["by_day"].as_array().unwrap().len(), 7);
    let bad = s
        .req(Method::GET, "/api/public/summary?range=1y")
        .send()
        .await
        .unwrap();
    assert_eq!(bad.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn an_uploaded_picture_replaces_the_one_from_id_until_removed() {
    const PNG: &[u8] = b"\x89PNG\r\n\x1a\nnot really pixels";
    let from_id = "https://id.purduehackers.com/avatar/test.svg";
    let s = TestServer::start().await;
    let (cookie, ada) = opt_in(&s, "ada").await;
    s.ingest(&ada.token, usage("a1", 1000)).await;
    let put = |bytes: &'static [u8]| {
        s.session(Method::PUT, "/api/me/picture", &cookie)
            .body(bytes)
            .send()
    };

    let me: Value = put(PNG).await.unwrap().json().await.unwrap();
    let url = me["user"]["picture"].as_str().unwrap().to_owned();
    assert!(url.starts_with("/api/public/picture/"));
    let res = s.req(Method::GET, &url).send().await.unwrap();
    assert_eq!(res.headers()["content-type"], "image/png");
    assert_eq!(res.headers()["x-content-type-options"], "nosniff");
    assert_eq!(&res.bytes().await.unwrap()[..], PNG);
    let board = public_get(&s, "/api/leaderboard?range=7d").await;
    assert_eq!(board["entries"][0]["picture"], url);

    // Signing in again refreshes ID's picture but keeps the upload.
    let again = s.login("ada").await;
    assert_eq!(s.get_json("/api/me", &again).await["user"]["picture"], url);

    assert_eq!(
        put(b"<svg onload=alert(1)>").await.unwrap().status(),
        StatusCode::BAD_REQUEST
    );
    let mut big = PNG.to_vec();
    big.resize(300 * 1024, 0);
    assert_eq!(
        put(big.leak()).await.unwrap().status(),
        StatusCode::PAYLOAD_TOO_LARGE
    );
    let anyone = s.req(Method::PUT, "/api/me/picture").body(PNG).send().await;
    assert!(anyone.unwrap().status().is_client_error());

    // A replacement gets a new address, and the old one is gone.
    let me: Value = put(PNG).await.unwrap().json().await.unwrap();
    assert_ne!(me["user"]["picture"], url);
    let old = s.req(Method::GET, &url).send().await.unwrap();
    assert_eq!(old.status(), StatusCode::NOT_FOUND);

    let removed = s.session(Method::DELETE, "/api/me/picture", &cookie);
    let me: Value = removed.send().await.unwrap().json().await.unwrap();
    assert_eq!(me["user"]["picture"], from_id);
}

#[tokio::test]
async fn github_and_editor_heartbeats_feed_the_live_board_until_the_user_opts_out() {
    let up = MockUpstream::start().await;
    let s = TestServer::start_with(HashMap::from([
        ("GITHUB_API_URL", up.origin.clone()),
        ("GITHUB_TOKEN", "test-token".into()),
        ("ACTIVITY_POLL_SECS", "1".into()),
        ("GITHUB_EVENTS_POLL_SECS", "1".into()),
    ]))
    .await;
    let day = today();
    up.set_github(&day, 3);

    let (cookie, paired) = opt_in(&s, "ada").await;
    let res = patch_me(&s, &cookie, json!({ "github": "ada-gh" })).await;
    assert_eq!(res.status(), StatusCode::OK);
    let me: Value = res.json().await.unwrap();
    assert_eq!(me["user"]["github"], "ada-gh");

    let key = paired.token.clone();
    let turn = |on: bool| {
        s.session(Method::PATCH, "/api/coding", &cookie)
            .json(&json!({ "enabled": on }))
            .send()
    };
    let off: Value = s.get_json("/api/coding", &cookie).await;
    assert_eq!(off["enabled"], false);
    assert!(off["api_url"].as_str().unwrap().ends_with("/api/coding"));
    let beats = |key: &str, secs_ago: &[i64]| {
        let now = now_ms() / 1000;
        let body: Vec<Value> = secs_ago
            .iter()
            .map(|a| json!({ "time": now - a, "entity": "/secret/path.rs", "type": "file" }))
            .collect();
        s.req(Method::POST, "/api/coding/users/current/heartbeats.bulk")
            .bearer_auth(key)
            .json(&body)
            .send()
    };

    let bad = beats("phtt_dt_nope", &[10]).await.unwrap();
    assert_eq!(bad.status(), StatusCode::UNAUTHORIZED);
    let before = beats(&key, &[30, 0]).await.unwrap();
    assert_eq!(before.status(), StatusCode::CREATED);
    assert_eq!(
        s.get_json("/api/activity", &cookie).await["wakatime"]["total"],
        0,
        "off until the member turns it on"
    );
    assert_eq!(turn(true).await.unwrap().status(), StatusCode::NO_CONTENT);

    let mine = loop {
        let mine = s.get_json("/api/activity", &cookie).await;
        if mine["github"]["link"]["synced_ms"].is_i64() {
            break mine;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    assert_eq!(mine["github"]["total"], 3);
    assert_eq!(mine["wakatime"]["total"], 0);
    assert!(mine["github"]["link"]["error"].is_null());
    let live = public_get(&s, "/api/public/live").await;
    assert!(
        live["feed"].as_array().unwrap().is_empty(),
        "the first sync backfills quietly"
    );

    up.set_github(&day, 5);
    let at = chrono::Utc::now().to_rfc3339();
    up.set_events(vec![
        json!({ "id": "e1", "type": "PushEvent", "created_at": at, "repo": { "name": "secret/repo" },
                "payload": { "size": 3, "distinct_size": 2, "commits": [{ "message": "private words" }] } }),
        json!({ "id": "e2", "type": "WatchEvent", "created_at": at, "payload": {} }),
    ]);
    let sent = beats(&key, &[120, 60, 0]).await.unwrap();
    assert_eq!(sent.status(), StatusCode::CREATED);
    let sent: Value = sent.json().await.unwrap();
    assert_eq!(sent["responses"].as_array().unwrap().len(), 3);
    let mine = s.get_json("/api/activity", &cookie).await;
    assert_eq!(mine["wakatime"]["total"], 120);
    assert!(mine["wakatime"]["link"]["synced_ms"].as_i64().unwrap() > 0);
    let live = eventually(&s, "/api/public/live", |l| {
        l["feed"].as_array().unwrap().len() == 2
    })
    .await;
    let rise = |kind: &str| {
        live["feed"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["kind"] == kind)
            .unwrap()["delta"]
            .clone()
    };
    assert_eq!(rise("github"), 2);
    assert_eq!(rise("wakatime"), 120);
    let push = live["feed"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["kind"] == "github")
        .unwrap();
    assert_eq!(push["what"], "push");
    assert!(
        !live.to_string().contains("secret"),
        "repo and message never leave the server"
    );
    let by_coding = public_get(&s, "/api/leaderboard?range=7d&by=coding").await;
    assert_eq!(by_coding["entries"][0]["handle"], "ada");
    assert_eq!(by_coding["entries"][0]["coding_s"], 120);
    assert_eq!(by_coding["entries"][0]["commits"], 5);
    let by_commits = public_get(&s, "/api/leaderboard?range=7d&by=commits").await;
    assert_eq!(by_commits["entries"][0]["commits"], 5);
    assert_eq!(
        public_get(&s, "/api/leaderboard?range=all&by=tokens").await["entries"],
        json!([]),
        "no tokens, so not ranked by tokens"
    );
    let days = public_get(&s, "/api/public/activity").await;
    assert_eq!(days["github"]["total"], 5);
    assert_eq!(days["wakatime"]["total"], 120);

    assert_eq!(
        patch_me(&s, &cookie, json!({ "public": false }))
            .await
            .status(),
        StatusCode::OK
    );
    let live = public_get(&s, "/api/public/live").await;
    assert!(live["feed"].as_array().unwrap().is_empty());
    assert_eq!(
        public_get(&s, "/api/public/activity").await["github"]["total"],
        0
    );

    assert_eq!(
        patch_me(&s, &cookie, json!({ "github": "" }))
            .await
            .status(),
        StatusCode::OK
    );
    let pause = turn;
    assert_eq!(pause(false).await.unwrap().status(), StatusCode::NO_CONTENT);
    let held = beats(&key, &[30, 0]).await.unwrap();
    assert_eq!(held.status(), StatusCode::CREATED);
    let mine = s.get_json("/api/activity", &cookie).await;
    assert_eq!(
        mine["wakatime"]["total"], 120,
        "paused heartbeats are dropped"
    );
    assert_eq!(mine["wakatime"]["link"]["enabled"], false);
    assert_eq!(pause(true).await.unwrap().status(), StatusCode::NO_CONTENT);
    let mine = s.get_json("/api/activity", &cookie).await;
    assert!(mine["github"]["link"].is_null());
    let gone = s
        .session(
            Method::DELETE,
            &format!("/api/devices/{}", paired.device_id),
            &cookie,
        )
        .send()
        .await
        .unwrap();
    assert!(gone.status().is_success());
    let revoked = beats(&key, &[5]).await.unwrap();
    assert_eq!(revoked.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn linking_rejects_bad_input_and_stolen_accounts() {
    let up = MockUpstream::start().await;
    let s = TestServer::start_with(HashMap::from([
        ("GITHUB_API_URL", up.origin.clone()),
        ("GITHUB_TOKEN", "test-token".into()),
        ("ACTIVITY_POLL_SECS", "3600".into()),
    ]))
    .await;
    let ada = s.login("ada").await;
    let bob = s.login("bob").await;
    for bad in [json!({ "github": "-bad-" }), json!({ "github": "a b" })] {
        assert_eq!(
            patch_me(&s, &ada, bad.clone()).await.status(),
            StatusCode::BAD_REQUEST,
            "{bad}"
        );
    }
    assert_eq!(
        patch_me(&s, &ada, json!({ "github": "Ada-GH" }))
            .await
            .status(),
        StatusCode::OK
    );
    assert_eq!(
        patch_me(&s, &bob, json!({ "github": "ada-gh" }))
            .await
            .status(),
        StatusCode::CONFLICT
    );
    assert_eq!(
        patch_me(&s, &ada, json!({ "github": "Ada-GH" }))
            .await
            .status(),
        StatusCode::OK
    );

    assert_eq!(
        patch_me(&s, &bob, json!({ "github": "ghost" }))
            .await
            .status(),
        StatusCode::OK
    );
    let error = loop {
        let mine = s.get_json("/api/activity", &bob).await;
        if let Some(e) = mine["github"]["link"]["error"].as_str() {
            break e.to_owned();
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    assert_eq!(error, "GitHub user not found");
}

#[tokio::test]
async fn github_linking_is_refused_without_a_server_token() {
    let s = TestServer::start().await;
    let cookie = s.login("ada").await;
    let res = patch_me(&s, &cookie, json!({ "github": "ada" })).await;
    assert_eq!(res.status(), StatusCode::SERVICE_UNAVAILABLE);
    let mine = s.get_json("/api/activity", &cookie).await;
    assert_eq!(mine["github"]["configured"], false);
    assert_eq!(mine["wakatime"]["configured"], true);
    assert!(mine["wakatime"]["link"].is_null());
}

#[tokio::test]
async fn pages_have_their_own_urls_and_stats_report_busy_hours() {
    let s = TestServer::start().await;
    let page = |path: &'static str| {
        let s = &s;
        async move {
            s.req(Method::GET, path)
                .send()
                .await
                .unwrap()
                .text()
                .await
                .unwrap()
        }
    };
    assert!(page("/me").await.contains("Your dashboard"));
    assert!(page("/install").await.contains("Install the"));
    assert!(page("/u/ada").await.contains("id=\"member\""));
    let home = page("/").await;
    assert!(home.contains("Token leaderboard"));
    assert_eq!(
        page("/no-such-page").await,
        home,
        "unknown paths fall back to the home page"
    );

    let (cookie, ada) = opt_in(&s, "ada").await;
    s.ingest(&ada.token, usage("h1", 10)).await;
    let stats = s.get_json("/api/stats?range=7d", &cookie).await;
    let hours = stats["by_hour"].as_array().unwrap();
    assert_eq!(hours.len(), 1);
    assert!(hours[0]["hour"].as_i64().unwrap() < 24);
    assert_eq!(hours[0]["requests"], 1);
}

fn profile_settings(visibility: &str) -> Value {
    json!({ "visibility": visibility, "bio": " Hello ", "link": "https://ada.dev", "accent": "teal",
            "sections": ["badges", "stats", "year", "models", "agents"], "pins": ["tokens-1"] })
}

async fn put_profile(s: &TestServer, cookie: &str, body: Value) -> StatusCode {
    let req = s.session(Method::PUT, "/api/me/profile", cookie);
    req.json(&body).send().await.unwrap().status()
}

#[tokio::test]
async fn profiles_show_bio_stats_and_badges() {
    let s = TestServer::start().await;
    let (cookie, ada) = opt_in(&s, "ada").await;
    s.ingest(&ada.token, usage("a1", 1_300_000_000)).await;
    let (_, grace) = opt_in(&s, "grace").await;
    s.ingest(&grace.token, usage("g1", 1_500_000_000)).await;
    let status = put_profile(&s, &cookie, profile_settings("public")).await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    let p = public_get(&s, "/api/public/users/ada").await;
    assert_eq!(p["bio"], "Hello");
    assert_eq!(p["link"], "https://ada.dev/");
    assert_eq!(p["accent"], "teal");
    assert_eq!(p["sections"][0], "badges");
    assert_eq!(p["pins"], json!(["tokens-1"]));
    assert_eq!(p["rank"], 2);
    assert_eq!(p["totals"]["input"], 1_300_000_000);
    assert_eq!(p["streak"], json!({ "current": 1, "longest": 1 }));
    assert_eq!(
        p["days"]["tokens"],
        json!([{ "day": today(), "value": 1_300_000_000 }])
    );
    assert_eq!(p["by_model"][0]["model"], "gpt-5.5");
    assert_eq!(p["mine"], false);
    assert!(p.get("visibility").is_none());
    let badges = p["badges"].as_array().unwrap();
    let level = |id: &str| badges.iter().find(|b| b["id"] == id).unwrap()["level"].clone();
    assert_eq!(level("tokens"), 1);
    assert_eq!(level("streak"), 0);

    for (key, bad) in [
        ("link", json!("javascript:alert(1)")),
        ("bio", json!("a".repeat(281))),
        ("accent", json!("url(evil)")),
        ("sections", json!(["stats", "stats"])),
        ("pins", json!(["nope-1"])),
        ("visibility", json!("everyone")),
    ] {
        let mut body = profile_settings("public");
        body[key] = bad;
        let status = put_profile(&s, &cookie, body).await;
        assert!(status.is_client_error(), "{key}: {status}");
    }
}

#[tokio::test]
async fn profile_visibility_is_the_owners_choice_and_starts_private() {
    let s = TestServer::start().await;
    let (ada, dev) = opt_in(&s, "ada").await;
    s.ingest(&dev.token, usage("a1", 1_300_000_000)).await;
    let bob = s.login("bob").await;
    let path = "/api/public/users/ada";
    // What the owner, another member and a signed-out visitor get.
    let seen = || async {
        let mut out = Vec::new();
        for cookie in [Some(&ada), Some(&bob), None] {
            let req = match cookie {
                Some(c) => s.session(Method::GET, path, c),
                None => s.req(Method::GET, path),
            };
            let res = req.send().await.unwrap();
            if res.status().is_success() {
                assert_eq!(res.headers()["cache-control"], "private, no-store");
            } else {
                assert_eq!(res.status(), StatusCode::NOT_FOUND);
            }
            out.push(res.status().is_success());
        }
        out
    };
    let on_board = || async {
        public_get(&s, "/api/leaderboard?range=7d").await["entries"][0]["profile"].clone()
    };
    assert_eq!(seen().await, [true, false, false], "private by default");
    assert_eq!(on_board().await, Value::Null);
    put_profile(&s, &ada, profile_settings("members")).await;
    assert_eq!(seen().await, [true, true, false]);
    assert_eq!(on_board().await, "members");
    put_profile(&s, &ada, profile_settings("public")).await;
    assert_eq!(seen().await, [true, true, true]);
    assert_eq!(on_board().await, "public");
    put_profile(&s, &ada, profile_settings("private")).await;
    assert_eq!(seen().await, [true, false, false]);
}

#[tokio::test]
async fn hidden_profile_sections_never_leave_the_server() {
    let s = TestServer::start().await;
    let (ada, dev) = opt_in(&s, "ada").await;
    s.ingest(&dev.token, usage("a1", 1_345_678_901)).await;
    let mut body = profile_settings("public");
    body["sections"] = json!(["badges"]);
    put_profile(&s, &ada, body).await;

    let p = public_get(&s, "/api/public/users/ada").await;
    for key in ["totals", "rank", "best_day", "days", "by_model", "by_agent"] {
        assert!(p.get(key).is_none(), "{key} is hidden");
    }
    assert_eq!(p["badges"][0]["level"], 1);
    assert!(!p.to_string().contains("1345678901"));

    let mine = s.get_json("/api/public/users/ada", &ada).await;
    assert_eq!(mine["totals"]["input"], 1_345_678_901);
    assert_eq!(mine["visibility"], "public");
    assert_eq!(mine["mine"], true);
}

#[tokio::test]
async fn unchanged_files_are_not_sent_twice() {
    let s = TestServer::start().await;
    let first = s.req(Method::GET, "/site.css").send().await.unwrap();
    assert_eq!(first.headers()["cache-control"], "no-cache");
    let tag = first.headers()["etag"].clone();
    let again = s
        .req(Method::GET, "/site.css")
        .header("if-none-match", &tag);
    let again = again.send().await.unwrap();
    assert_eq!(again.status(), StatusCode::NOT_MODIFIED);
    assert_eq!(again.headers()["etag"], tag);
    assert!(again.bytes().await.unwrap().is_empty());
    let other = s
        .req(Method::GET, "/home.css")
        .header("if-none-match", &tag);
    assert_eq!(other.send().await.unwrap().status(), StatusCode::OK);
}
