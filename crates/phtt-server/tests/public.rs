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
    let (_, ada) = opt_in(&s, "ada").await;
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
async fn linked_github_and_wakatime_feed_the_live_board_until_the_user_opts_out() {
    let up = MockUpstream::start().await;
    let s = TestServer::start_with(HashMap::from([
        ("GITHUB_API_URL", up.origin.clone()),
        ("GITHUB_TOKEN", "test-token".into()),
        ("WAKATIME_ORIGIN", up.origin.clone()),
        ("ACTIVITY_POLL_SECS", "1".into()),
    ]))
    .await;
    let day = today();
    up.set_github(&day, 3);
    up.set_wakatime(&day, 1800);

    let (cookie, _) = opt_in(&s, "ada").await;
    let res = patch_me(
        &s,
        &cookie,
        json!({ "github": "ada-gh", "wakatime": up.share_url() }),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let me: Value = res.json().await.unwrap();
    assert_eq!(me["user"]["github"], "ada-gh");
    assert_eq!(me["user"]["wakatime"], "@ada");

    let mine = loop {
        let mine = s.get_json("/api/activity", &cookie).await;
        if mine["github"]["link"]["synced_ms"].is_i64()
            && mine["wakatime"]["link"]["synced_ms"].is_i64()
        {
            break mine;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    assert_eq!(mine["github"]["total"], 3);
    assert_eq!(mine["wakatime"]["total"], 1800);
    assert!(mine["github"]["link"]["error"].is_null());
    let live = public_get(&s, "/api/public/live").await;
    assert!(
        live["feed"].as_array().unwrap().is_empty(),
        "the first sync backfills quietly"
    );

    up.set_github(&day, 5);
    up.set_wakatime(&day, 2400);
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
    assert_eq!(rise("wakatime"), 600);
    let days = public_get(&s, "/api/public/activity").await;
    assert_eq!(days["github"]["total"], 5);
    assert_eq!(days["wakatime"]["total"], 2400);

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
        patch_me(&s, &cookie, json!({ "github": "", "wakatime": "" }))
            .await
            .status(),
        StatusCode::OK
    );
    let mine = s.get_json("/api/activity", &cookie).await;
    assert!(mine["github"]["link"].is_null());
    assert_eq!(mine["wakatime"]["total"], 0);
}

#[tokio::test]
async fn linking_rejects_bad_input_and_stolen_accounts() {
    let up = MockUpstream::start().await;
    let s = TestServer::start_with(HashMap::from([
        ("GITHUB_API_URL", up.origin.clone()),
        ("GITHUB_TOKEN", "test-token".into()),
        ("WAKATIME_ORIGIN", up.origin.clone()),
        ("ACTIVITY_POLL_SECS", "3600".into()),
    ]))
    .await;
    let ada = s.login("ada").await;
    let bob = s.login("bob").await;
    for bad in [
        json!({ "github": "-bad-" }),
        json!({ "github": "a b" }),
        json!({ "wakatime": "https://evil.test/share/@ada/1a2b3c4d-1111-2222-3333-444455556666.json" }),
        json!({ "wakatime": format!("{}/api/v1/users/current/summaries", up.origin) }),
    ] {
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
