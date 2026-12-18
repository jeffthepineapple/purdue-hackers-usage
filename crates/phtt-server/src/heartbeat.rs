//! A WakaTime-compatible heartbeat endpoint, so editor plugins can report coding time here and
//! never touch wakatime.com. A plugin points its `api_url` at `/api/coding` and uses a token made
//! on the dashboard as its `api_key`.
//!
//! Only the time of each heartbeat is read. Files, projects, languages, and branches in the
//! payload are ignored and never stored. Time between two heartbeats counts as coding when the
//! gap is at most `TIMEOUT_MS`, the same rule WakaTime applies.

use std::collections::BTreeMap;

use axum::extract::{Query, State};
use axum::http::header::AUTHORIZATION;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use rusqlite::{params, Connection, OptionalExtension};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::auth::SessionUser;
use crate::error::ApiError;
use crate::tokens::{hash_token, random_b64};
use crate::{now_ms, Shared};

const TOKEN_PREFIX: &str = "phtt_wk_";
const TIMEOUT_MS: i64 = 15 * 60_000;
/// Heartbeats this far ahead of the server clock are clock skew, not coding.
const FUTURE_MS: i64 = 5 * 60_000;
/// Heartbeats older than this arrive from a plugin's offline queue after the day is settled.
const PAST_MS: i64 = 7 * 86_400_000;
/// New credit within this window of the last one extends the live feed's latest rise.
const BURST_MS: i64 = 10 * 60_000;
const MAX_DAY_SECONDS: i64 = 86_400;
const MAX_BATCH: usize = 1_000;

fn api_url(state: &Shared) -> String {
    format!(
        "{}/api/coding",
        state.config.public_url.trim_end_matches('/')
    )
}

/// The plugin's API key, from `Authorization: Basic base64(key)` as the WakaTime clients send it,
/// a bearer token, or an `api_key` query value.
fn presented_key(headers: &HeaderMap, query: &KeyQuery) -> Option<String> {
    if let Some(value) = headers.get(AUTHORIZATION).and_then(|v| v.to_str().ok()) {
        if let Some(raw) = value.strip_prefix("Basic ") {
            let bytes = STANDARD.decode(raw.trim()).ok()?;
            return String::from_utf8(bytes).ok().map(|s| s.trim().to_owned());
        }
        if let Some(raw) = value.strip_prefix("Bearer ") {
            return Some(raw.trim().to_owned());
        }
    }
    query.api_key.clone()
}

#[derive(Deserialize, Default)]
pub struct KeyQuery {
    api_key: Option<String>,
}

fn heartbeat_times(body: &Value) -> Result<Vec<i64>, ApiError> {
    let items: Vec<&Value> = match body {
        Value::Array(items) => items.iter().collect(),
        Value::Object(_) => vec![body],
        _ => {
            return Err(ApiError::bad_request(
                "expected a heartbeat or a list of them",
            ))
        }
    };
    if items.len() > MAX_BATCH {
        return Err(ApiError::bad_request("too many heartbeats in one request"));
    }
    Ok(items
        .iter()
        .filter_map(|h| h["time"].as_f64())
        .filter(|t| t.is_finite() && *t > 0.0)
        .map(|t| (t * 1000.0) as i64)
        .collect())
}

/// Credits the gaps between heartbeats to their days. Returns the seconds added.
fn record(
    conn: &mut Connection,
    user_id: &str,
    mut times: Vec<i64>,
    now: i64,
) -> Result<i64, ApiError> {
    times.retain(|t| *t <= now + FUTURE_MS && *t >= now - PAST_MS);
    times.sort_unstable();
    let tx = conn.transaction()?;
    let mut last: i64 = tx
        .query_row(
            "SELECT last_ms FROM heartbeat_tokens WHERE user_id = ?1",
            [user_id],
            |r| r.get(0),
        )
        .optional()?
        .unwrap_or(0);
    let mut credit: BTreeMap<String, i64> = BTreeMap::new();
    for t in times {
        if t <= last {
            continue;
        }
        if last > 0 && t - last <= TIMEOUT_MS {
            *credit
                .entry(crate::stats::utc_day(t).to_string())
                .or_default() += t - last;
        }
        last = t;
    }
    tx.execute(
        "UPDATE heartbeat_tokens SET last_ms = MAX(last_ms, ?2) WHERE user_id = ?1",
        params![user_id, last],
    )?;
    let mut added = 0;
    for (day, ms) in credit {
        let seconds = (ms + 500) / 1000;
        if seconds == 0 {
            continue;
        }
        let prev: Option<(i64, i64)> = tx
            .query_row(
                "SELECT value, updated_ms FROM activity_days WHERE user_id = ?1 AND kind = 'wakatime' AND day = ?2",
                params![user_id, day],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let (value, delta) = match prev {
            Some((v, at)) => {
                let value = (v + seconds).min(MAX_DAY_SECONDS);
                let extra = value - v;
                let current: i64 = tx.query_row(
                    "SELECT delta FROM activity_days WHERE user_id = ?1 AND kind = 'wakatime' AND day = ?2",
                    params![user_id, day],
                    |r| r.get(0),
                )?;
                (
                    value,
                    if now - at <= BURST_MS {
                        current + extra
                    } else {
                        extra
                    },
                )
            }
            None => (seconds.min(MAX_DAY_SECONDS), seconds.min(MAX_DAY_SECONDS)),
        };
        tx.execute(
            "INSERT INTO activity_days(user_id, kind, day, value, delta, updated_ms)
             VALUES (?1, 'wakatime', ?2, ?3, ?4, ?5)
             ON CONFLICT(user_id, kind, day) DO UPDATE SET value = ?3, delta = ?4, updated_ms = ?5",
            params![user_id, day, value, delta, now],
        )?;
        added += value - prev.map_or(0, |p| p.0);
    }
    tx.commit()?;
    Ok(added)
}

async fn authenticate_and_record(
    state: &Shared,
    headers: &HeaderMap,
    query: &KeyQuery,
    body: &Value,
) -> Result<usize, ApiError> {
    let key = presented_key(headers, query)
        .filter(|k| k.starts_with(TOKEN_PREFIX))
        .ok_or_else(|| ApiError::unauthorized("missing or invalid API key"))?;
    let times = heartbeat_times(body)?;
    let count = match body {
        Value::Array(items) => items.len(),
        _ => 1,
    };
    let hash = hash_token(&key);
    state
        .db
        .call(move |conn| {
            let row: Option<(String, bool)> = conn
                .query_row(
                    "SELECT user_id, enabled FROM heartbeat_tokens WHERE token_hash = ?1",
                    [hash],
                    |r| Ok((r.get(0)?, r.get::<_, i64>(1)? != 0)),
                )
                .optional()?;
            let (user_id, enabled) =
                row.ok_or_else(|| ApiError::unauthorized("missing or invalid API key"))?;
            if !enabled {
                // Accepted so the plugin does not queue and retry, but nothing is kept.
                return Ok(0);
            }
            record(conn, &user_id, times, now_ms())
        })
        .await?;
    Ok(count)
}

/// `POST /api/coding/users/current/heartbeats`: one heartbeat, WakaTime's response shape.
pub async fn single(
    State(state): State<Shared>,
    headers: HeaderMap,
    Query(query): Query<KeyQuery>,
    Json(body): Json<Value>,
) -> Result<Response, ApiError> {
    authenticate_and_record(&state, &headers, &query, &body).await?;
    Ok((
        StatusCode::CREATED,
        Json(json!({ "data": { "id": random_b64(9) } })),
    )
        .into_response())
}

/// `POST /api/coding/users/current/heartbeats.bulk`: many heartbeats, one status each.
pub async fn bulk(
    State(state): State<Shared>,
    headers: HeaderMap,
    Query(query): Query<KeyQuery>,
    Json(body): Json<Value>,
) -> Result<Response, ApiError> {
    let count = authenticate_and_record(&state, &headers, &query, &body).await?;
    let responses: Vec<Value> = (0..count)
        .map(|_| json!([{ "data": { "id": random_b64(9) } }, 201]))
        .collect();
    Ok((StatusCode::CREATED, Json(json!({ "responses": responses }))).into_response())
}

/// `GET /api/coding`: whether the caller has a token, and when a plugin last reported.
pub async fn status(
    State(state): State<Shared>,
    user: SessionUser,
) -> Result<Json<Value>, ApiError> {
    let url = api_url(&state);
    let row: Option<(i64, bool)> = state
        .db
        .call(move |conn| {
            Ok(conn
                .query_row(
                    "SELECT last_ms, enabled FROM heartbeat_tokens WHERE user_id = ?1",
                    [&user.user_id],
                    |r| Ok((r.get(0)?, r.get::<_, i64>(1)? != 0)),
                )
                .optional()?)
        })
        .await?;
    Ok(Json(json!({
        "api_url": url,
        "connected": row.is_some(),
        "enabled": row.is_some_and(|r| r.1),
        "last_ms": row.map(|r| r.0).filter(|l| *l > 0),
    })))
}

#[derive(Deserialize)]
pub struct Toggle {
    enabled: bool,
}

/// `PATCH /api/coding`: pauses or resumes recording. The key keeps working and recorded days stay.
pub async fn set_enabled(
    State(state): State<Shared>,
    user: SessionUser,
    Json(body): Json<Toggle>,
) -> Result<StatusCode, ApiError> {
    let changed = state
        .db
        .call(move |conn| {
            Ok(conn.execute(
                "UPDATE heartbeat_tokens SET enabled = ?2 WHERE user_id = ?1",
                params![user.user_id, body.enabled as i64],
            )?)
        })
        .await?;
    if changed == 0 {
        return Err(ApiError::not_found());
    }
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /api/coding/token`: makes or replaces the caller's token. It is shown once.
pub async fn create_token(
    State(state): State<Shared>,
    user: SessionUser,
) -> Result<Json<Value>, ApiError> {
    let token = format!("{TOKEN_PREFIX}{}", random_b64(24));
    let hash = hash_token(&token);
    state
        .db
        .call(move |conn| {
            Ok(conn.execute(
                "INSERT INTO heartbeat_tokens(user_id, token_hash, last_ms) VALUES (?1, ?2, 0)
                 ON CONFLICT(user_id) DO UPDATE SET token_hash = ?2, enabled = 1",
                params![user.user_id, hash],
            )?)
        })
        .await?;
    Ok(Json(json!({ "token": token, "api_url": api_url(&state) })))
}

/// `DELETE /api/coding`: removes the token. Recorded days stay.
pub async fn delete_token(
    State(state): State<Shared>,
    user: SessionUser,
) -> Result<StatusCode, ApiError> {
    state
        .db
        .call(move |conn| {
            Ok(conn.execute(
                "DELETE FROM heartbeat_tokens WHERE user_id = ?1",
                [&user.user_id],
            )?)
        })
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conn() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE heartbeat_tokens(user_id TEXT PRIMARY KEY, token_hash TEXT UNIQUE, last_ms INTEGER NOT NULL DEFAULT 0, enabled INTEGER NOT NULL DEFAULT 1);
             CREATE TABLE activity_days(user_id TEXT, kind TEXT NOT NULL, day TEXT NOT NULL, value INTEGER NOT NULL,
                delta INTEGER NOT NULL DEFAULT 0, updated_ms INTEGER NOT NULL DEFAULT 0, PRIMARY KEY (user_id, kind, day));
             INSERT INTO heartbeat_tokens(user_id, token_hash) VALUES ('u', 'h');",
        )
        .unwrap();
        conn
    }

    fn total(conn: &Connection) -> i64 {
        conn.query_row(
            "SELECT COALESCE(SUM(value), 0) FROM activity_days",
            [],
            |r| r.get(0),
        )
        .unwrap()
    }

    #[test]
    fn gaps_within_the_timeout_count_and_longer_ones_do_not() {
        let mut c = conn();
        let now = now_ms();
        let t = |secs: i64| now - secs * 1000;
        // 100 s ago, 40 s ago (60 s credit), then a 20 minute break, then 10 s later (10 s credit).
        let times = vec![
            t(100),
            t(40),
            t(40) + 20 * 60_000,
            t(40) + 20 * 60_000 + 10_000,
        ];
        let times: Vec<i64> = times
            .into_iter()
            .filter(|x| *x <= now + FUTURE_MS)
            .collect();
        let added = record(&mut c, "u", times, now).unwrap();
        assert_eq!(added, 60);
        assert_eq!(total(&c), 60);
    }

    #[test]
    fn repeats_and_old_heartbeats_are_not_counted_twice() {
        let mut c = conn();
        let now = now_ms();
        let batch = vec![now - 120_000, now - 60_000, now];
        assert_eq!(record(&mut c, "u", batch.clone(), now).unwrap(), 120);
        assert_eq!(record(&mut c, "u", batch, now).unwrap(), 0);
        assert_eq!(
            record(&mut c, "u", vec![now - 30 * 86_400_000], now).unwrap(),
            0
        );
        assert_eq!(total(&c), 120);
    }

    #[test]
    fn keys_come_from_basic_bearer_or_query() {
        let mut h = HeaderMap::new();
        let none = KeyQuery::default();
        h.insert(
            AUTHORIZATION,
            format!("Basic {}", STANDARD.encode("phtt_wk_x"))
                .parse()
                .unwrap(),
        );
        assert_eq!(presented_key(&h, &none).as_deref(), Some("phtt_wk_x"));
        h.insert(AUTHORIZATION, "Bearer phtt_wk_y".parse().unwrap());
        assert_eq!(presented_key(&h, &none).as_deref(), Some("phtt_wk_y"));
        let q = KeyQuery {
            api_key: Some("phtt_wk_z".into()),
        };
        assert_eq!(
            presented_key(&HeaderMap::new(), &q).as_deref(),
            Some("phtt_wk_z")
        );
    }
}
