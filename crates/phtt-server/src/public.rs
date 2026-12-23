//! Unauthenticated read endpoints behind the public homepage.
//!
//! Anything that names a person comes only from users who opted in and set a handle. Event times
//! are floored to the minute. `summary` is anonymous aggregate usage across everyone.

use std::collections::HashMap;

use axum::extract::{Query, State};
use axum::http::header::CACHE_CONTROL;
use axum::response::{IntoResponse, Response};
use axum::Json;
use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::activity::{self, Kind, Scope};
use crate::error::ApiError;
use crate::stats::{zero_filled, DayRow, Range, Sums, SUMS, TOTAL};
use crate::{now_ms, Shared};

const MINUTE_MS: i64 = 60_000;
const WINDOW_MIN: i64 = 15;
/// Per kind of event, so a busy minute of tokens cannot push commits off the feed.
const FEED_LIMIT: i64 = 300;
const PUBLIC: &str = "us.public = 1 AND us.handle IS NOT NULL";
const CACHE: &str = "public, max-age=5";

fn floor_minute(ms: i64) -> i64 {
    ms - ms.rem_euclid(MINUTE_MS)
}

/// The time from which `feed` is complete. A kind that filled its limit was cut at its oldest event.
fn feed_from_ms(feed: &[Value], since: i64) -> i64 {
    let mut kinds: HashMap<&str, (i64, i64)> = HashMap::new();
    for event in feed {
        let at = event["at_ms"].as_i64().unwrap_or(0);
        let (count, oldest) = kinds
            .entry(event["kind"].as_str().unwrap_or(""))
            .or_insert((0, at));
        *count += 1;
        *oldest = at.min(*oldest);
    }
    kinds
        .into_values()
        .filter(|(count, _)| *count >= FEED_LIMIT)
        .map(|(_, oldest)| oldest)
        .fold(since, i64::max)
}

/// `GET /api/public/live`: the last 15 minutes for opted-in users.
pub async fn live(State(state): State<Shared>) -> Result<Response, ApiError> {
    let now = now_ms();
    let since = now - WINDOW_MIN * MINUTE_MS;
    let body = state
        .db
        .call(move |conn| {
            let mut per_user: HashMap<String, UserWindow> = HashMap::new();
            let mut stmt = conn.prepare(&format!(
                "SELECT us.handle, u.model, {TOTAL}, COUNT(*), MAX(u.ts_ms)
                 FROM usage u JOIN devices d ON d.id = u.device_id JOIN users us ON us.id = d.user_id
                 WHERE {PUBLIC} AND u.ts_ms >= ?1 GROUP BY us.handle, u.model"
            ))?;
            let rows = stmt.query_map([since], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, i64>(4)?,
                ))
            })?;
            for row in rows {
                let (handle, model, tokens, requests, last) = row?;
                per_user.entry(handle).or_default().add(model, tokens, requests, last);
            }
            let devices: i64 = conn.query_row(
                &format!(
                    "SELECT COUNT(DISTINCT u.device_id) FROM usage u JOIN devices d ON d.id = u.device_id
                     JOIN users us ON us.id = d.user_id WHERE {PUBLIC} AND u.ts_ms >= ?1"
                ),
                [since],
                |r| r.get(0),
            )?;
            let totals: HashMap<String, i64> = conn
                .prepare(&format!(
                    "SELECT us.handle, {TOTAL} FROM usage u JOIN devices d ON d.id = u.device_id
                     JOIN users us ON us.id = d.user_id WHERE {PUBLIC} GROUP BY us.id"
                ))?
                .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?
                .collect::<rusqlite::Result<_>>()?;

            let tokens: i64 = per_user.values().map(|u| u.tokens).sum();
            let requests: i64 = per_user.values().map(|u| u.requests).sum();
            let mut users: Vec<_> = per_user.into_iter().collect();
            users.sort_by(|a, b| b.1.tokens.cmp(&a.1.tokens).then_with(|| a.0.cmp(&b.0)));
            let users: Vec<Value> = users
                .into_iter()
                .map(|(handle, u)| {
                    json!({
                        "total": totals.get(&handle).copied().unwrap_or(0),
                        "handle": handle,
                        "recent": u.tokens,
                        "model": u.model,
                        "last_ms": floor_minute(u.last_ms),
                    })
                })
                .collect();

            let mut feed: Vec<Value> = conn
                .prepare(&format!(
                    "SELECT us.handle, u.ts_ms / {MINUTE_MS}, u.model, {TOTAL}
                     FROM usage u JOIN devices d ON d.id = u.device_id JOIN users us ON us.id = d.user_id
                     WHERE {PUBLIC} AND u.ts_ms >= ?1
                     GROUP BY us.handle, u.ts_ms / {MINUTE_MS}, u.model
                     ORDER BY u.ts_ms / {MINUTE_MS} DESC LIMIT ?2"
                ))?
                .query_map(params![since, FEED_LIMIT], |r| {
                    Ok(json!({
                        "handle": r.get::<_, String>(0)?,
                        "kind": "tokens",
                        "at_ms": r.get::<_, i64>(1)? * MINUTE_MS,
                        "model": r.get::<_, Option<String>>(2)?,
                        "tokens": r.get::<_, i64>(3)?,
                    }))
                })?
                .collect::<rusqlite::Result<_>>()?;
            for mut event in activity::recent(conn, since, FEED_LIMIT)? {
                event["at_ms"] = json!(floor_minute(event["at_ms"].as_i64().unwrap_or(0)));
                feed.push(event);
            }
            feed.sort_by_key(|e| std::cmp::Reverse(e["at_ms"].as_i64().unwrap_or(0)));
            let feed_from = feed_from_ms(&feed, since);

            Ok(json!({
                "now_ms": now,
                "window_minutes": WINDOW_MIN,
                "active_users": users.len(),
                "active_devices": devices,
                "tokens": tokens,
                "tokens_per_minute": tokens / WINDOW_MIN,
                "requests": requests,
                "users": users,
                "feed": feed,
                "feed_from_ms": feed_from,
            }))
        })
        .await?;
    Ok(([(CACHE_CONTROL, CACHE)], Json(body)).into_response())
}

#[derive(Default)]
struct UserWindow {
    tokens: i64,
    requests: i64,
    model: Option<String>,
    last_ms: i64,
}

impl UserWindow {
    fn add(&mut self, model: Option<String>, tokens: i64, requests: i64, last: i64) {
        self.tokens += tokens;
        self.requests += requests;
        if last >= self.last_ms {
            self.last_ms = last;
            self.model = model;
        }
    }
}

#[derive(Deserialize)]
pub struct SummaryQuery {
    range: Option<String>,
}

#[derive(Serialize)]
struct ModelRow {
    provider: Option<String>,
    model: Option<String>,
    #[serde(flatten)]
    sums: Sums,
}

/// `GET /api/public/summary`: anonymous totals, per-day tokens, and top models across everyone.
pub async fn summary(
    State(state): State<Shared>,
    Query(q): Query<SummaryQuery>,
) -> Result<Response, ApiError> {
    let range = Range::parse(q.range.as_deref())?;
    let now = now_ms();
    let since = range.since_ms(now);
    let body = state
        .db
        .call(move |conn| {
            let totals = conn.query_row(
                &format!("SELECT {SUMS}, COUNT(DISTINCT d.user_id) FROM usage u JOIN devices d ON d.id = u.device_id WHERE u.ts_ms >= ?1"),
                [since],
                |r| Ok((Sums::read(r, 0)?, r.get::<_, i64>(5)?)),
            )?;
            let by_day = conn
                .prepare(&format!(
                    "SELECT strftime('%Y-%m-%d', u.ts_ms / 1000, 'unixepoch') AS day, {SUMS}
                     FROM usage u WHERE u.ts_ms >= ?1 GROUP BY day ORDER BY day"
                ))?
                .query_map([since], |r| Ok(DayRow { day: r.get(0)?, sums: Sums::read(r, 1)? }))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let by_model = conn
                .prepare(&format!(
                    "SELECT u.provider, u.model, {SUMS} FROM usage u WHERE u.ts_ms >= ?1
                     GROUP BY u.provider, u.model ORDER BY {TOTAL} DESC, u.provider, u.model LIMIT 30"
                ))?
                .query_map([since], |r| Ok(ModelRow { provider: r.get(0)?, model: r.get(1)?, sums: Sums::read(r, 2)? }))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let by_day = if range == Range::All { by_day } else { zero_filled(since, now, by_day) };
            Ok(json!({
                "range": range.name(),
                "since_ms": since,
                "participants": totals.1,
                "totals": totals.0,
                "by_day": by_day,
                "by_model": by_model,
            }))
        })
        .await?;
    Ok(([(CACHE_CONTROL, "public, max-age=30")], Json(body)).into_response())
}

/// `GET /api/public/activity`: commit and coding-time days summed over opted-in users.
pub async fn activity_days(State(state): State<Shared>) -> Result<Response, ApiError> {
    let body = state
        .db
        .call(|conn| {
            let now = now_ms();
            let mut out = serde_json::Map::new();
            for kind in Kind::ALL {
                out.insert(
                    kind.as_str().into(),
                    activity::daily(conn, kind, Scope::Public, now)?,
                );
            }
            Ok(Value::Object(out))
        })
        .await?;
    Ok(([(CACHE_CONTROL, "public, max-age=30")], Json(body)).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn events(kind: &str, count: i64, oldest: i64) -> Vec<Value> {
        (0..count)
            .map(|i| json!({ "kind": kind, "at_ms": oldest + i }))
            .collect()
    }

    #[test]
    fn a_full_kind_moves_the_start_of_the_feed() {
        let mut feed = events("github", 2, 1_000);
        assert_eq!(feed_from_ms(&feed, 500), 500);
        feed.extend(events("tokens", FEED_LIMIT, 7_000));
        assert_eq!(feed_from_ms(&feed, 500), 7_000);
        assert_eq!(feed_from_ms(&[], 500), 500);
    }
}
