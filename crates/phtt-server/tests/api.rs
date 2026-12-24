mod common;

use std::collections::HashMap;
use std::time::Duration;

use common::mock_id::{random_key, sign, KID};
use common::{now_ms, TestServer};
use phtt_core::consts::CLI_CLIENT_ID;
use phtt_server::Config;
use reqwest::{Method, StatusCode};
use serde_json::{json, Value};

const DAY: i64 = 86_400_000;

fn record(event_id: &str, ts_ms: i64, agent: &str, extra: Value) -> Value {
    let mut r = json!({ "event_id": event_id, "ts_ms": ts_ms, "agent": agent });
    r.as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    r
}

#[tokio::test]
async fn device_nicknames_are_private_and_can_be_cleared() {
    let s = TestServer::start().await;
    let owner = s.login("nickname-owner").await;
    let other = s.login("nickname-other").await;
    let dev = s.pair("nickname-owner").await;
    let path = format!("/api/devices/{}", dev.device_id);

    let patch = |cookie: &str, nickname: Value| {
        s.session(Method::PATCH, &path, cookie)
            .json(&json!({ "nickname": nickname }))
    };
    assert_eq!(
        patch(&other, json!("not yours"))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        patch(&owner, json!("x".repeat(81)))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        patch(&owner, json!("bad\nname"))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        patch(&owner, json!("  MacBook  "))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        s.ingest(&dev.token, json!({ "records": [record("nickname-test", now_ms(), "codex", json!({ "input": 1 }))] }))
            .await.status(),
        StatusCode::OK
    );
    let devices = s.get_json("/api/devices", &owner).await;
    assert_eq!(devices["devices"][0]["nickname"], "MacBook");
    assert!(s.get_json("/api/devices", &other).await["devices"]
        .as_array()
        .unwrap()
        .is_empty());
    assert_eq!(
        patch(&owner, json!("  ")).send().await.unwrap().status(),
        StatusCode::NO_CONTENT
    );
    assert!(s.get_json("/api/devices", &owner).await["devices"][0]["nickname"].is_null());
}

#[tokio::test]
async fn pairing_issues_a_working_device_token() {
    let s = TestServer::start().await;
    let res = s
        .pair_with(&s.mock.mint("ada-sub", "Ada", CLI_CLIENT_ID))
        .await;
    assert_eq!(res.status(), StatusCode::OK);
    let body: Value = res.json().await.unwrap();
    assert!(body["device_id"].as_str().unwrap().starts_with("dev_"));
    let token = body["device_token"].as_str().unwrap();
    assert!(token.starts_with("phtt_dt_"));
    assert_eq!(body["user"], json!({ "id": "ada-sub", "name": "Ada" }));

    let ping = s
        .device(Method::GET, "/api/ping", token)
        .send()
        .await
        .unwrap();
    assert_eq!(ping.status(), StatusCode::OK);
    assert_eq!(ping.json::<Value>().await.unwrap(), json!({ "ok": true }));
    let bogus = s
        .device(Method::GET, "/api/ping", "phtt_dt_not-a-real-token")
        .send()
        .await
        .unwrap();
    assert_eq!(bogus.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn pairing_rejects_every_kind_of_bad_id_token() {
    let s = TestServer::start().await;
    let m = &s.mock;
    let now = now_ms() / 1000;
    let valid = m.mint("sub", "Name", CLI_CLIENT_ID);
    let with = |patch: Value| {
        let mut c = m.claims("sub", "Name", CLI_CLIENT_ID);
        c.as_object_mut()
            .unwrap()
            .extend(patch.as_object().unwrap().clone());
        sign(&m.header(), &c, m.key())
    };
    let parts: Vec<&str> = valid.split('.').collect();
    let other_claims = with(json!({ "sub": "someone-else" }));
    let tampered = format!(
        "{}.{}.{}",
        parts[0],
        other_claims.split('.').nth(1).unwrap(),
        parts[2]
    );
    let b64 = |v: Value| {
        use base64::Engine;
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(v.to_string())
    };
    let claims = m.claims("sub", "Name", CLI_CLIENT_ID);

    let cases: Vec<(&str, String)> = vec![
        (
            "wrong aud",
            m.mint("sub", "Name", "https://elsewhere.example/oauth/cli.json"),
        ),
        (
            "wrong iss",
            with(json!({ "iss": "https://id.example.org/api/auth" })),
        ),
        (
            "expired",
            with(json!({ "exp": now - 3600, "iat": now - 7200 })),
        ),
        (
            "iat in the future",
            with(json!({ "iat": now + 3600, "exp": now + 7200 })),
        ),
        ("aud list without us", with(json!({ "aud": ["a", "b"] }))),
        ("tampered payload", tampered),
        (
            "alg none",
            format!(
                "{}.{}.",
                b64(json!({ "alg": "none", "kid": KID })),
                b64(claims.clone())
            ),
        ),
        (
            "alg HS256",
            format!(
                "{}.{}.{}",
                b64(json!({ "alg": "HS256", "kid": KID })),
                b64(claims.clone()),
                parts[2]
            ),
        ),
        (
            "alg HS256 over a valid Ed25519 signature",
            sign(&json!({ "alg": "HS256", "kid": KID }), &claims, m.key()),
        ),
        (
            "alg none over a valid Ed25519 signature",
            sign(&json!({ "alg": "none", "kid": KID }), &claims, m.key()),
        ),
        (
            "wrong key, known kid",
            sign(&m.header(), &claims, &random_key()),
        ),
        (
            "wrong key, unknown kid",
            sign(
                &json!({ "alg": "EdDSA", "kid": "other" }),
                &claims,
                &random_key(),
            ),
        ),
        ("garbage", "not-a-jwt".into()),
    ];
    for (name, token) in cases {
        let res = s.pair_with(&token).await;
        assert_eq!(res.status(), StatusCode::UNAUTHORIZED, "{name}");
        assert!(
            res.json::<Value>().await.unwrap()["error"].is_string(),
            "{name}"
        );
    }
    let aud_list = with(json!({ "aud": ["a", CLI_CLIENT_ID] }));
    assert_eq!(
        s.pair_with(&aud_list).await.status(),
        StatusCode::OK,
        "aud list containing the client id"
    );
}

#[tokio::test]
async fn ingest_upserts_by_event_id_and_validates_records() {
    let s = TestServer::start().await;
    let cookie = s.login("ada").await;
    let dev = s.pair("ada").await;
    let now = now_ms();

    let first = s
        .ingest(&dev.token, json!({ "records": [record("e1", now, "codex", json!({ "input": 10, "model": "m1" }))] }))
        .await;
    assert_eq!(
        first.json::<Value>().await.unwrap(),
        json!({ "accepted": 1 })
    );
    let correction = s
        .ingest(&dev.token, json!({ "records": [record("e1", now, "codex", json!({ "input": 3, "output": 1, "model": "m2" }))] }))
        .await;
    assert_eq!(correction.status(), StatusCode::OK);
    let stats = s.get_json("/api/stats?range=7d", &cookie).await;
    assert_eq!(stats["totals"]["input"], 3);
    assert_eq!(stats["totals"]["output"], 1);
    assert_eq!(stats["totals"]["requests"], 1);
    assert_eq!(stats["by_model"][0]["model"], "m2");

    let mixed = s
        .ingest(
            &dev.token,
            json!({ "records": [
                record("ok", now, "pi", json!({ "input": 1 })),
                record("unknown-agent", now, "cursor", json!({ "input": 1 })),
                record("future", now + DAY + 60_000, "pi", json!({ "input": 1 })),
                record(&"x".repeat(65), now, "pi", json!({ "input": 1 })),
                record("huge", now, "pi", json!({ "input": (1u64 << 53) + 1 })),
                record("negative", now, "pi", json!({ "input": -1 })),
            ], "sources": [
                { "agent": "pi", "state": "active", "last_event_ms": now, "detail": "d".repeat(300) },
                { "agent": "cursor", "state": "active" },
            ] }),
        )
        .await;
    assert_eq!(
        mixed.json::<Value>().await.unwrap(),
        json!({ "accepted": 1 })
    );

    let devices = s.get_json("/api/devices", &cookie).await;
    let sources = &devices["devices"][0]["sources"];
    assert_eq!(sources.as_array().unwrap().len(), 1);
    assert_eq!(sources[0]["agent"], "pi");
    assert_eq!(sources[0]["detail"].as_str().unwrap().chars().count(), 120);
    assert!(devices["devices"][0]["last_seen_ms"].as_i64().unwrap() >= now - 5_000);
}

#[tokio::test]
async fn ingest_rejects_oversized_batches_with_413() {
    let s = TestServer::start().await;
    let dev = s.pair("ada").await;
    let now = now_ms();
    let records: Vec<Value> = (0..501)
        .map(|i| record(&format!("e{i}"), now, "codex", json!({ "input": 1 })))
        .collect();
    let res = s.ingest(&dev.token, json!({ "records": records })).await;
    assert_eq!(res.status(), StatusCode::PAYLOAD_TOO_LARGE);
    let records: Vec<Value> = (0..500)
        .map(|i| record(&format!("e{i}"), now, "codex", json!({ "input": 1 })))
        .collect();
    let res = s.ingest(&dev.token, json!({ "records": records })).await;
    assert_eq!(
        res.json::<Value>().await.unwrap(),
        json!({ "accepted": 500 })
    );
}

#[tokio::test]
async fn revoked_devices_get_401_and_keep_usage_unless_purged() {
    let s = TestServer::start().await;
    let cookie = s.login("ada").await;
    let now = now_ms();
    let a = s.pair("ada").await;
    let b = s.pair("ada").await;
    let c = s.pair("ada").await;
    for (dev, id) in [(&a, "a"), (&b, "b"), (&c, "c")] {
        s.ingest(
            &dev.token,
            json!({ "records": [record(id, now, "codex", json!({ "input": 1 }))] }),
        )
        .await;
    }

    let self_revoke = s
        .device(Method::DELETE, "/api/device", &a.token)
        .send()
        .await
        .unwrap();
    assert_eq!(self_revoke.status(), StatusCode::NO_CONTENT);
    let after = s.ingest(&a.token, json!({ "records": [] })).await;
    assert_eq!(after.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        s.get_json("/api/stats?range=7d", &cookie).await["totals"]["requests"],
        3,
        "usage kept"
    );

    let purge_self = s
        .device(Method::DELETE, "/api/device?purge=1", &b.token)
        .send()
        .await
        .unwrap();
    assert_eq!(purge_self.status(), StatusCode::NO_CONTENT);
    assert_eq!(
        s.get_json("/api/stats?range=7d", &cookie).await["totals"]["requests"],
        2
    );

    let path = format!("/api/devices/{}?purge=1", c.device_id);
    let res = s
        .session(Method::DELETE, &path, &cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
    assert_eq!(
        s.ingest(&c.token, json!({})).await.status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        s.get_json("/api/stats?range=7d", &cookie).await["totals"]["requests"],
        1
    );

    let devices = s.get_json("/api/devices", &cookie).await;
    let revoked: Vec<bool> = devices["devices"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["revoked"].as_bool().unwrap())
        .collect();
    assert_eq!(revoked, [true, true, true]);
}

#[tokio::test]
async fn users_cannot_read_or_purge_each_other() {
    let s = TestServer::start().await;
    let alice = s.login("alice").await;
    let _bob = s.login("bob").await;
    let bob_dev = s.pair("bob").await;
    s.ingest(
        &bob_dev.token,
        json!({ "records": [record("b1", now_ms(), "codex", json!({ "input": 9 }))] }),
    )
    .await;

    let stats = s.get_json("/api/stats?range=all", &alice).await;
    assert_eq!(stats["totals"]["requests"], 0);
    assert_eq!(stats["by_agent"], json!([]));
    let peek = s
        .session(
            Method::GET,
            &format!("/api/stats?device={}", bob_dev.device_id),
            &alice,
        )
        .send()
        .await
        .unwrap();
    assert_eq!(peek.status(), StatusCode::NOT_FOUND);
    assert_eq!(
        s.get_json("/api/devices", &alice).await["devices"],
        json!([])
    );

    let purge = format!("/api/devices/{}?purge=1", bob_dev.device_id);
    let res = s
        .session(Method::DELETE, &purge, &alice)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    let still = s
        .device(Method::GET, "/api/ping", &bob_dev.token)
        .send()
        .await
        .unwrap();
    assert_eq!(still.status(), StatusCode::OK, "bob's device still works");
    let bob = s.login("bob").await;
    assert_eq!(
        s.get_json("/api/stats?range=all", &bob).await["totals"]["input"],
        9
    );
}

#[tokio::test]
async fn stats_match_a_hand_computed_dataset() {
    let s = TestServer::start().await;
    let cookie = s.login("ada").await;
    let dev = s.pair("ada").await;
    let now = now_ms();
    let midnight = now - now % DAY;
    let records = json!([
        record(
            "today",
            midnight,
            "codex",
            json!({ "provider": "openai", "model": "gpt-5.5", "input": 100, "output": 50, "cache_read": 1000, "reasoning": 20 })
        ),
        record(
            "two-days",
            midnight - 2 * DAY + 5_000,
            "codex",
            json!({ "provider": "openai", "model": "gpt-5.5", "input": 10, "output": 5 })
        ),
        record(
            "null-model",
            midnight - 2 * DAY + 9_000,
            "claude-code",
            json!({ "provider": "anthropic", "host": "t3", "input": 1, "output": 2, "cache_read": 3, "cache_write": 4 })
        ),
        record(
            "six-days",
            midnight - 6 * DAY,
            "omp",
            json!({ "output": 7 })
        ),
        record(
            "ten-days",
            midnight - 10 * DAY,
            "pi",
            json!({ "provider": "openai", "model": "gpt-5.5", "input": 1000 })
        ),
    ]);
    let res = s.ingest(&dev.token, json!({ "records": records })).await;
    assert_eq!(res.json::<Value>().await.unwrap(), json!({ "accepted": 5 }));

    let week = s.get_json("/api/stats?range=7d", &cookie).await;
    assert_eq!(week["range"], "7d");
    assert_eq!(week["since_ms"], midnight - 6 * DAY);
    assert_eq!(
        week["totals"],
        json!({ "input": 111, "output": 64, "cache_read": 1003, "cache_write": 4, "reasoning": 20, "requests": 4 })
    );
    let day = |offset: i64| {
        chrono::DateTime::from_timestamp_millis(midnight - offset * DAY)
            .unwrap()
            .date_naive()
            .to_string()
    };
    let zero = json!({ "input": 0, "output": 0, "cache_read": 0, "cache_write": 0, "requests": 0 });
    let mut expected_days = Vec::new();
    for offset in (0..7).rev() {
        let mut row = match offset {
            6 => {
                json!({ "input": 0, "output": 7, "cache_read": 0, "cache_write": 0, "requests": 1 })
            }
            2 => {
                json!({ "input": 11, "output": 7, "cache_read": 3, "cache_write": 4, "requests": 2 })
            }
            0 => {
                json!({ "input": 100, "output": 50, "cache_read": 1000, "cache_write": 0, "requests": 1 })
            }
            _ => zero.clone(),
        };
        row["day"] = json!(day(offset));
        expected_days.push(row);
    }
    assert_eq!(week["by_day"], json!(expected_days));
    assert_eq!(
        week["by_agent"],
        json!([
            { "agent": "codex", "input": 110, "output": 55, "cache_read": 1000, "cache_write": 0, "requests": 2 },
            { "agent": "claude-code", "input": 1, "output": 2, "cache_read": 3, "cache_write": 4, "requests": 1 },
            { "agent": "omp", "input": 0, "output": 7, "cache_read": 0, "cache_write": 0, "requests": 1 },
        ])
    );
    assert_eq!(
        week["by_model"],
        json!([
            { "provider": "openai", "model": "gpt-5.5", "agent": "codex", "input": 110, "output": 55, "cache_read": 1000, "cache_write": 0, "requests": 2 },
            { "provider": "anthropic", "model": null, "agent": "claude-code", "input": 1, "output": 2, "cache_read": 3, "cache_write": 4, "requests": 1 },
            { "provider": null, "model": null, "agent": "omp", "input": 0, "output": 7, "cache_read": 0, "cache_write": 0, "requests": 1 },
        ])
    );
    assert_eq!(
        week["by_host"],
        json!([
            { "host": null, "input": 110, "output": 62, "cache_read": 1000, "cache_write": 0, "requests": 3 },
            { "host": "t3", "input": 1, "output": 2, "cache_read": 3, "cache_write": 4, "requests": 1 },
        ])
    );

    let month = s.get_json("/api/stats?range=30d", &cookie).await;
    assert_eq!(month["by_day"].as_array().unwrap().len(), 30);
    assert_eq!(month["totals"]["input"], 1111);
    assert_eq!(month["by_agent"][1]["agent"], "pi");

    let all = s.get_json("/api/stats?range=all", &cookie).await;
    assert_eq!(all["since_ms"], 0);
    assert_eq!(
        all["by_day"].as_array().unwrap().len(),
        4,
        "no zero fill for all"
    );

    let last_day = s.get_json("/api/stats?range=24h", &cookie).await;
    assert_eq!(last_day["totals"]["requests"], 1);

    let codex = s
        .get_json("/api/stats?range=30d&agent=codex", &cookie)
        .await;
    assert_eq!(codex["totals"]["input"], 110);
    let model = s
        .get_json("/api/stats?range=30d&model=gpt-5.5", &cookie)
        .await;
    assert_eq!(model["totals"]["input"], 1110);
    let device = s
        .get_json(
            &format!("/api/stats?range=30d&device={}", dev.device_id),
            &cookie,
        )
        .await;
    assert_eq!(device["totals"]["requests"], 5);
    for bad in ["/api/stats?range=1y", "/api/stats?agent=cursor"] {
        let res = s.session(Method::GET, bad, &cookie).send().await.unwrap();
        assert_eq!(res.status(), StatusCode::BAD_REQUEST, "{bad}");
    }
}

#[tokio::test]
async fn leaderboard_lists_only_public_users_with_handles() {
    let s = TestServer::start().await;
    let now = now_ms();
    for (sub, handle, public, input) in [
        ("alice", Some("alice"), true, 50),
        ("bob", None, true, 500),
        ("carol", Some("carol"), false, 900),
        ("dave", Some("dave"), true, 70),
    ] {
        let cookie = s.login(sub).await;
        let mut patch = json!({ "public": public });
        if let Some(h) = handle {
            patch["handle"] = json!(h);
        }
        let res = s
            .session(Method::PATCH, "/api/me", &cookie)
            .json(&patch)
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let dev = s.pair(sub).await;
        s.ingest(&dev.token, json!({ "records": [record("r", now, "codex", json!({ "input": input, "output": 1 }))] })).await;
    }
    let board: Value = s
        .req(Method::GET, "/api/leaderboard?range=7d")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        board,
        json!({ "range": "7d", "by": "tokens", "entries": [
            { "handle": "dave", "total": 71, "input": 70, "output": 1, "cache_read": 0, "cache_write": 0, "picture": "https://id.purduehackers.com/avatar/test.svg", "coding_s": 0, "commits": 0, "profile": null },
            { "handle": "alice", "total": 51, "input": 50, "output": 1, "cache_read": 0, "cache_write": 0, "picture": "https://id.purduehackers.com/avatar/test.svg", "coding_s": 0, "commits": 0, "profile": null },
        ] })
    );
    let day = s
        .req(Method::GET, "/api/leaderboard?range=24h")
        .send()
        .await
        .unwrap();
    assert_eq!(day.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn profile_handles_are_validated_and_unique() {
    let s = TestServer::start().await;
    let alice = s.login("alice").await;
    let bob = s.login("bob").await;
    let me = s.get_json("/api/me", &alice).await;
    assert_eq!(
        me,
        json!({ "user": { "id": "alice", "name": "alice", "handle": null, "public": false, "picture": "https://id.purduehackers.com/avatar/test.svg" } })
    );

    let set = |cookie: &str, body: Value| {
        s.session(Method::PATCH, "/api/me", cookie)
            .json(&body)
            .send()
    };
    let res = set(&alice, json!({ "handle": "ada", "public": true }))
        .await
        .unwrap();
    assert_eq!(
        res.json::<Value>().await.unwrap()["user"],
        json!({ "id": "alice", "name": "alice", "handle": "ada", "public": true, "picture": "https://id.purduehackers.com/avatar/test.svg" })
    );
    assert_eq!(
        set(&bob, json!({ "handle": "ada" }))
            .await
            .unwrap()
            .status(),
        StatusCode::CONFLICT
    );
    for bad in ["A", "Ada", "a", "has space"] {
        assert_eq!(
            set(&bob, json!({ "handle": bad })).await.unwrap().status(),
            StatusCode::BAD_REQUEST,
            "{bad}"
        );
    }

    let signed_out = s.req(Method::GET, "/api/me").send().await.unwrap();
    assert_eq!(signed_out.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn deleting_the_account_removes_devices_and_sessions() {
    let s = TestServer::start().await;
    let cookie = s.login("ada").await;
    let dev = s.pair("ada").await;
    s.ingest(
        &dev.token,
        json!({ "records": [record("r", now_ms(), "codex", json!({ "input": 1 }))] }),
    )
    .await;
    let res = s
        .session(Method::DELETE, "/api/me", &cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
    assert_eq!(
        s.session(Method::GET, "/api/me", &cookie)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        s.device(Method::GET, "/api/ping", &dev.token)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    let fresh = s.login("ada").await;
    assert_eq!(
        s.get_json("/api/stats?range=all", &fresh).await["totals"]["requests"],
        0
    );
}

#[tokio::test]
async fn sse_delivers_usage_and_device_events_after_ingest() {
    let s = TestServer::start().await;
    let cookie = s.login("ada").await;
    let dev = s.pair("ada").await;
    let mut stream = s
        .session(Method::GET, "/api/stream", &cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(stream.status(), StatusCode::OK);
    assert!(stream.headers()["content-type"]
        .to_str()
        .unwrap()
        .starts_with("text/event-stream"));

    s.ingest(
        &dev.token,
        json!({ "records": [record("live", 1_700_000_000_000, "codex", json!({ "provider": "openai", "model": "gpt-5.5", "input": 4, "output": 2, "reasoning": 1 }))] }),
    )
    .await;

    let mut seen = String::new();
    while !(seen.contains("event: usage") && seen.contains("event: device")) {
        let chunk = tokio::time::timeout(Duration::from_secs(5), stream.chunk())
            .await
            .expect("event in time")
            .unwrap()
            .unwrap();
        seen.push_str(std::str::from_utf8(&chunk).unwrap());
    }
    let data_after = |event: &str| -> Value {
        let rest = &seen[seen.find(&format!("event: {event}")).unwrap()..];
        let line = rest.lines().find(|l| l.starts_with("data: ")).unwrap();
        serde_json::from_str(&line["data: ".len()..]).unwrap()
    };
    assert_eq!(
        data_after("usage"),
        json!({ "agent": "codex", "provider": "openai", "model": "gpt-5.5", "ts_ms": 1_700_000_000_000i64,
                "input": 4, "output": 2, "cache_read": 0, "cache_write": 0 })
    );
    assert_eq!(data_after("device")["id"], dev.device_id);

    let other = s.login("bob").await;
    let mut bob_stream = s
        .session(Method::GET, "/api/stream", &other)
        .send()
        .await
        .unwrap();
    s.ingest(
        &dev.token,
        json!({ "records": [record("again", now_ms(), "codex", json!({ "input": 1 }))] }),
    )
    .await;
    let leaked = tokio::time::timeout(Duration::from_millis(300), bob_stream.chunk()).await;
    assert!(leaked.is_err(), "another user's stream stays silent");
}

#[tokio::test]
async fn cookie_writes_need_the_csrf_header_and_same_origin() {
    let s = TestServer::start().await;
    let cookie = s.login("ada").await;
    let bare = s
        .req(Method::PATCH, "/api/me")
        .header("cookie", &cookie)
        .json(&json!({ "public": true }))
        .send()
        .await
        .unwrap();
    assert_eq!(bare.status(), StatusCode::FORBIDDEN);
    let cross = s
        .session(Method::PATCH, "/api/me", &cookie)
        .header("origin", "https://evil.example")
        .json(&json!({ "public": true }))
        .send()
        .await
        .unwrap();
    assert_eq!(cross.status(), StatusCode::FORBIDDEN);
    let same = s
        .session(Method::PATCH, "/api/me", &cookie)
        .header("origin", &s.base)
        .json(&json!({ "public": true }))
        .send()
        .await
        .unwrap();
    assert_eq!(same.status(), StatusCode::OK);
    for (method, path) in [
        (Method::DELETE, "/api/me"),
        (Method::POST, "/auth/logout"),
        (Method::DELETE, "/api/devices/dev_x"),
    ] {
        let res = s
            .req(method, path)
            .header("cookie", &cookie)
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::FORBIDDEN, "{path}");
    }
    let dev_login = s
        .req(Method::POST, "/auth/dev-login")
        .json(&json!({ "name": "x" }))
        .send()
        .await
        .unwrap();
    assert_eq!(dev_login.status(), StatusCode::FORBIDDEN);

    let logout = s
        .session(Method::POST, "/auth/logout", &cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(logout.status(), StatusCode::NO_CONTENT);
    assert_eq!(
        s.session(Method::GET, "/api/me", &cookie)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn browser_login_rejects_a_forged_state() {
    let s = TestServer::start().await;
    let start = s.req(Method::GET, "/auth/login").send().await.unwrap();
    let flow = common::cookie_pair(&start, "phtt_oauth").unwrap();
    let authorize = start.headers()["location"].to_str().unwrap().to_string();
    let query: HashMap<String, String> = url::Url::parse(&authorize)
        .unwrap()
        .query_pairs()
        .into_owned()
        .collect();
    assert_eq!(query["client_id"], format!("{}/oauth/web.json", s.base));
    assert_eq!(query["redirect_uri"], format!("{}/auth/callback", s.base));
    assert_eq!(query["scope"], "openid profile");
    assert_eq!(query["code_challenge_method"], "S256");

    let back = s.http.get(&authorize).send().await.unwrap();
    let callback = back.headers()["location"]
        .to_str()
        .unwrap()
        .replace(&format!("state={}", query["state"]), "state=forged");
    let res = s
        .http
        .get(&callback)
        .header("cookie", &flow)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    let no_cookie = s
        .http
        .get(back.headers()["location"].to_str().unwrap())
        .send()
        .await
        .unwrap();
    assert_eq!(no_cookie.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn dev_login_creates_a_session() {
    let s = TestServer::start().await;
    let res = s
        .req(Method::POST, "/auth/dev-login")
        .header("X-Requested-With", "phtt")
        .json(&json!({ "name": "ada" }))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let cookie = common::cookie_pair(&res, "phtt_session").unwrap();
    assert_eq!(res.json::<Value>().await.unwrap()["user"]["id"], "dev:ada");
    assert_eq!(s.get_json("/api/me", &cookie).await["user"]["name"], "ada");
}

#[test]
fn dev_login_refuses_a_non_loopback_public_url() {
    let env = HashMap::from([
        ("PHTT_DEV_LOGIN", "1"),
        ("PUBLIC_URL", "https://tokens.purduehackers.com"),
    ]);
    let err = Config::from_lookup(|k| env.get(k).map(|v| v.to_string())).unwrap_err();
    assert!(err.to_string().contains("loopback"));
}

#[tokio::test]
async fn cli_client_metadata_names_its_own_url() {
    let s = TestServer::start().await;
    let res = s.req(Method::GET, "/oauth/cli.json").send().await.unwrap();
    assert_eq!(res.headers()["content-type"], "application/json");
    let doc: Value = res.json().await.unwrap();
    assert_eq!(doc["client_id"], CLI_CLIENT_ID);
    assert_eq!(
        doc["grant_types"],
        json!(["urn:ietf:params:oauth:grant-type:device_code"])
    );
    assert_eq!(doc["token_endpoint_auth_method"], "none");
    let origin = url::Url::parse(CLI_CLIENT_ID).unwrap().origin();
    assert_eq!(
        url::Url::parse(doc["client_uri"].as_str().unwrap())
            .unwrap()
            .origin(),
        origin
    );
}

#[tokio::test]
async fn serves_installers_as_plain_text() {
    let s = TestServer::start().await;
    for (path, marker) in [("/install.sh", "#!/bin/sh"), ("/install.ps1", "phtt")] {
        let res = s.req(Method::GET, path).send().await.unwrap();
        assert_eq!(res.status(), 200, "{path}");
        assert_eq!(
            res.headers()["content-type"],
            "text/plain; charset=utf-8",
            "{path}"
        );
        assert!(res.text().await.unwrap().contains(marker), "{path}");
    }
}

#[tokio::test]
async fn client_metadata_satisfies_id_rules() {
    let s = TestServer::start().await;
    let res = s.req(Method::GET, "/oauth/web.json").send().await.unwrap();
    assert_eq!(res.headers()["content-type"], "application/json");
    let doc: Value = res.json().await.unwrap();
    let client_id = format!("{}/oauth/web.json", s.base);
    assert_eq!(doc["client_id"], client_id);
    assert_eq!(
        doc["redirect_uris"],
        json!([format!("{}/auth/callback", s.base)])
    );
    assert_eq!(doc["grant_types"], json!(["authorization_code"]));
    assert_eq!(doc["response_types"], json!(["code"]));
    assert_eq!(doc["token_endpoint_auth_method"], "none");
    assert_eq!(doc["scope"], "openid profile");
    let origin = url::Url::parse(&client_id).unwrap().origin();
    for url in [&doc["client_uri"], &doc["redirect_uris"][0]] {
        assert_eq!(
            url::Url::parse(url.as_str().unwrap()).unwrap().origin(),
            origin
        );
    }
}

#[tokio::test]
async fn only_the_embed_page_can_be_framed() {
    let s = TestServer::start().await;
    let get = |path: &'static str, tag: Option<String>| {
        let mut req = s.req(Method::GET, path);
        if let Some(tag) = tag {
            req = req.header("if-none-match", tag);
        }
        async move { req.send().await.unwrap() }
    };
    for path in ["/embed/leaderboard", "/embed/u/ada?show=badges"] {
        let page = get(path, None).await;
        let tag = page.headers()["etag"].to_str().unwrap().to_owned();
        let again = get(path, Some(tag)).await;
        assert_eq!(again.status(), StatusCode::NOT_MODIFIED);
        for res in [&page, &again] {
            assert!(res.headers().get("x-frame-options").is_none(), "{path}");
            let csp = res.headers()["content-security-policy"].to_str().unwrap();
            assert!(!csp.contains("frame-ancestors") && csp.contains("script-src 'self'"));
        }
        assert!(page.text().await.unwrap().contains("id=\"frame\""));
    }
    for path in [
        "/",
        "/me",
        "/embed",
        "/u/ada",
        "/embedded",
        "/api/leaderboard",
        "/api/nope",
    ] {
        let res = get(path, None).await;
        assert_eq!(res.headers()["x-frame-options"], "DENY", "{path}");
        let csp = res.headers()["content-security-policy"].to_str().unwrap();
        assert!(csp.contains("frame-ancestors 'none'"), "{path}");
    }
}

#[tokio::test]
async fn pages_carry_security_headers_and_api_404s_are_json() {
    let s = TestServer::start().await;
    let page = s.req(Method::GET, "/").send().await.unwrap();
    assert_eq!(page.status(), StatusCode::OK);
    assert!(page.headers()["content-type"]
        .to_str()
        .unwrap()
        .starts_with("text/html"));
    let csp = page.headers()["content-security-policy"].to_str().unwrap();
    assert!(csp.contains("frame-ancestors 'none'") && csp.contains("script-src 'self'"));
    assert_eq!(page.headers()["x-content-type-options"], "nosniff");
    assert_eq!(page.headers()["referrer-policy"], "no-referrer");
    assert!(page.headers().get("access-control-allow-origin").is_none());

    let missing = s.req(Method::GET, "/api/nope").send().await.unwrap();
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
    assert!(missing.json::<Value>().await.unwrap()["error"].is_string());
    let health: Value = s
        .req(Method::GET, "/healthz")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(health, json!({ "ok": true }));
}
