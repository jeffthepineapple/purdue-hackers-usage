//! Off-harness activity that sits next to token usage: GitHub commits ("updoots") and coding
//! time. One value per day, and a rise becomes a `delta` the live board can show.
//!
//! GitHub links a public login. The server reads its contribution calendar through GraphQL on an
//! interval. Coding time is pushed by editor plugins through `heartbeat.rs`, never pulled.

use std::time::Duration;

use axum::extract::State;
use axum::http::StatusCode;
use axum::Json;
use chrono::NaiveDate;
use rusqlite::{params, Connection, ErrorCode, OptionalExtension};
use serde_json::{json, Value};

use crate::auth::SessionUser;
use crate::error::ApiError;
use crate::{now_ms, Shared};

const QUERY: &str = "query($login:String!){user(login:$login){contributionsCollection{\
    contributionCalendar{weeks{contributionDays{date contributionCount}}}}}}";
const DAY_MS: i64 = 86_400_000;
/// Days of history the daily endpoints return.
pub const HISTORY_DAYS: i64 = 371;
/// Upper bounds that keep one bad upstream payload from storing nonsense.
const MAX_GITHUB_DAY: i64 = 100_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Github,
    Wakatime,
}

impl Kind {
    pub const ALL: [Kind; 2] = [Kind::Github, Kind::Wakatime];

    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Github => "github",
            Kind::Wakatime => "wakatime",
        }
    }

    fn parse(raw: &str) -> Option<Kind> {
        Kind::ALL.into_iter().find(|k| k.as_str() == raw)
    }

    fn max_day(self) -> i64 {
        match self {
            Kind::Github => MAX_GITHUB_DAY,
            Kind::Wakatime => 86_400,
        }
    }
}

/// GitHub logins: 1 to 39 letters, digits, or single hyphens, never at either end.
pub fn valid_login(login: &str) -> bool {
    (1..=39).contains(&login.len())
        && !login.starts_with('-')
        && !login.ends_with('-')
        && !login.contains("--")
        && login
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// Validates a GitHub login and returns what to store. An empty input means unlink.
pub fn parse_input(state: &Shared, input: &str) -> Result<String, ApiError> {
    let input = input.trim();
    if input.is_empty() {
        return Ok(String::new());
    }
    if state.config.github_token.is_none() {
        return Err(ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "GitHub tracking is not set up on this server yet",
        ));
    }
    valid_login(input)
        .then(|| input.to_owned())
        .ok_or_else(|| ApiError::bad_request("that is not a GitHub username"))
}

/// Links `stored` to the user, or unlinks the kind when empty. True when a sync is needed.
pub fn set_link(
    conn: &Connection,
    user_id: &str,
    kind: Kind,
    stored: &str,
) -> Result<bool, ApiError> {
    let kind_name = kind.as_str();
    if stored.is_empty() {
        conn.execute(
            "DELETE FROM activity_links WHERE user_id = ?1 AND kind = ?2",
            params![user_id, kind_name],
        )?;
        conn.execute(
            "DELETE FROM activity_days WHERE user_id = ?1 AND kind = ?2",
            params![user_id, kind_name],
        )?;
        conn.execute("DELETE FROM github_events WHERE user_id = ?1", [user_id])?;
        return Ok(false);
    }
    let current: Option<String> = conn
        .query_row(
            "SELECT ref FROM activity_links WHERE user_id = ?1 AND kind = ?2",
            params![user_id, kind_name],
            |r| r.get(0),
        )
        .optional()?;
    if current.is_some_and(|c| c.eq_ignore_ascii_case(stored)) {
        return Ok(false);
    }
    conn.execute(
        "DELETE FROM activity_days WHERE user_id = ?1 AND kind = ?2",
        params![user_id, kind_name],
    )?;
    conn.execute("DELETE FROM github_events WHERE user_id = ?1", [user_id])?;
    match conn.execute(
        "INSERT INTO activity_links(user_id, kind, ref) VALUES (?1, ?2, ?3)
         ON CONFLICT(user_id, kind) DO UPDATE SET ref = excluded.ref, synced_ms = NULL, error = NULL",
        params![user_id, kind_name, stored],
    ) {
        Err(rusqlite::Error::SqliteFailure(e, _)) if e.code == ErrorCode::ConstraintViolation => {
            Err(ApiError::new(StatusCode::CONFLICT, "that account is already linked to another user"))
        }
        other => other.map(|_| true).map_err(ApiError::from),
    }
}

/// The caller's linked accounts as `(kind, label)`.
pub fn links(conn: &Connection, user_id: &str) -> rusqlite::Result<Vec<(Kind, String)>> {
    let rows = conn
        .prepare("SELECT kind, ref FROM activity_links WHERE user_id = ?1")?
        .query_map([user_id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows
        .into_iter()
        .filter_map(|(k, r)| Kind::parse(&k).map(|k| (k, r)))
        .collect())
}

/// `(day, value)` for every day in a GraphQL contribution calendar.
fn parse_github(body: &Value) -> Result<Vec<(String, i64)>, &'static str> {
    let user = &body["data"]["user"];
    if user.is_null() {
        let not_found = body["errors"]
            .as_array()
            .is_some_and(|e| e.iter().any(|e| e["type"] == "NOT_FOUND"));
        return Err(if not_found || body["errors"].is_null() {
            "GitHub user not found"
        } else {
            "GitHub rejected the request"
        });
    }
    let weeks = user["contributionsCollection"]["contributionCalendar"]["weeks"]
        .as_array()
        .ok_or("unexpected GitHub response")?;
    Ok(weeks
        .iter()
        .flat_map(|w| w["contributionDays"].as_array().into_iter().flatten())
        .filter_map(|d| {
            Some((
                d["date"].as_str()?.to_owned(),
                d["contributionCount"].as_i64()?,
            ))
        })
        .collect())
}

async fn fetch_days(state: &Shared, login: &str) -> Result<Vec<(String, i64)>, String> {
    let token = state
        .config
        .github_token
        .clone()
        .ok_or("GitHub tracking is not set up")?;
    let response = state
        .http
        .post(format!("{}/graphql", state.config.github_api))
        .bearer_auth(token)
        .json(&json!({ "query": QUERY, "variables": { "login": login } }))
        .send()
        .await
        .map_err(|e| {
            tracing::warn!(error = %e, "GitHub request failed");
            "could not reach GitHub".to_owned()
        })?;
    if !response.status().is_success() {
        tracing::warn!(status = %response.status(), "GitHub request rejected");
        return Err("GitHub rejected the request".into());
    }
    let body: Value = response
        .json()
        .await
        .map_err(|_| "unexpected GitHub response".to_owned())?;
    parse_github(&body).map_err(str::to_owned)
}

/// Upserts one provider's days. A rise after the first sync becomes the day's latest `delta`,
/// which feeds the live board. The first sync backfills history without flooding it.
fn store_days(
    conn: &mut Connection,
    user_id: &str,
    kind: Kind,
    days: &[(String, i64)],
    now: i64,
) -> Result<(), ApiError> {
    let kind_name = kind.as_str();
    let tx = conn.transaction()?;
    let first: bool = tx.query_row(
        "SELECT synced_ms IS NULL FROM activity_links WHERE user_id = ?1 AND kind = ?2",
        params![user_id, kind_name],
        |r| r.get(0),
    )?;
    for (day, value) in days {
        if NaiveDate::parse_from_str(day, "%Y-%m-%d").is_err() {
            continue;
        }
        let value = (*value).clamp(0, kind.max_day());
        let prev: Option<i64> = tx
            .query_row(
                "SELECT value FROM activity_days WHERE user_id = ?1 AND kind = ?2 AND day = ?3",
                params![user_id, kind_name, day],
                |r| r.get(0),
            )
            .optional()?;
        match prev {
            None if value > 0 => {
                let (delta, at) = if first { (0, 0) } else { (value, now) };
                tx.execute(
                    "INSERT INTO activity_days(user_id, kind, day, value, delta, updated_ms)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![user_id, kind_name, day, value, delta, at],
                )?;
            }
            Some(p) if value > p => {
                tx.execute(
                    "UPDATE activity_days SET value = ?4, delta = ?5, updated_ms = ?6
                     WHERE user_id = ?1 AND kind = ?2 AND day = ?3",
                    params![user_id, kind_name, day, value, value - p, now],
                )?;
            }
            Some(p) if value < p => {
                tx.execute(
                    "UPDATE activity_days SET value = ?4 WHERE user_id = ?1 AND kind = ?2 AND day = ?3",
                    params![user_id, kind_name, day, value],
                )?;
            }
            _ => {}
        }
    }
    tx.commit()?;
    Ok(())
}

/// Refreshes every account the user has linked and records each outcome on its link.
pub async fn sync_user(state: Shared, user_id: String) {
    let id = user_id.clone();
    let rows: Vec<(String, String)> = state
        .db
        .call(move |conn| {
            Ok(conn
                .prepare(
                    "SELECT kind, ref FROM activity_links WHERE user_id = ?1 AND kind = 'github'",
                )?
                .query_map([&id], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await
        .unwrap_or_default();
    for (kind_name, stored) in rows {
        let Some(kind) = Kind::parse(&kind_name) else {
            continue;
        };
        let fetched = fetch_days(&state, &stored).await;
        let id = user_id.clone();
        let _ = state
            .db
            .call(move |conn| {
                let error = match fetched {
                    Ok(days) => {
                        store_days(conn, &id, kind, &days, now_ms())?;
                        None
                    }
                    Err(e) => Some(e),
                };
                Ok(conn.execute(
                    "UPDATE activity_links SET synced_ms = ?3, error = ?4 WHERE user_id = ?1 AND kind = ?2",
                    params![id, kind.as_str(), now_ms(), error],
                )?)
            })
            .await;
    }
}

/// Refreshes every linked user on an interval until shutdown.
pub async fn poll_loop(state: Shared) {
    let mut stop = state.shutdown.subscribe();
    let every = Duration::from_secs(state.config.activity_poll_secs);
    let mut wait = every.min(Duration::from_secs(30));
    loop {
        tokio::select! {
            _ = tokio::time::sleep(wait) => {}
            _ = stop.changed() => return,
        }
        wait = every;
        let ids: Vec<String> = state
            .db
            .call(|conn| {
                Ok(conn
                    .prepare("SELECT DISTINCT user_id FROM activity_links WHERE kind = 'github'")?
                    .query_map([], |r| r.get(0))?
                    .collect::<rusqlite::Result<Vec<_>>>()?)
            })
            .await
            .unwrap_or_default();
        for id in ids {
            sync_user(state.clone(), id).await;
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(1)) => {}
                _ = stop.changed() => return,
            }
        }
    }
}

/// Whose days to sum.
pub enum Scope<'a> {
    User(&'a str),
    /// Users who opted in to the public board and have a handle.
    Public,
}

/// One provider's per-day values over the last `HISTORY_DAYS`.
pub fn daily(conn: &Connection, kind: Kind, scope: Scope, now: i64) -> Result<Value, ApiError> {
    let since = now - HISTORY_DAYS * DAY_MS;
    let since_day = crate::stats::utc_day(since).to_string();
    let (filter, who) = match scope {
        Scope::User(id) => ("a.user_id = ?3", id),
        Scope::Public => ("us.public = 1 AND us.handle IS NOT NULL AND ?3 = ?3", ""),
    };
    let rows = conn
        .prepare(&format!(
            "SELECT a.day, SUM(a.value) FROM activity_days a JOIN users us ON us.id = a.user_id
             WHERE a.kind = ?1 AND a.day >= ?2 AND {filter} GROUP BY a.day ORDER BY a.day"
        ))?
        .query_map(params![kind.as_str(), since_day, who], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let total: i64 = rows.iter().map(|(_, v)| v).sum();
    Ok(json!({
        "since_ms": since,
        "total": total,
        "days": rows.into_iter().map(|(day, value)| json!({ "day": day, "value": value })).collect::<Vec<_>>(),
    }))
}

/// Opted-in activity since `since_ms`, newest first: `{handle, kind, delta, at_ms}`. GitHub rows
/// come from the events feed and carry a `what`. Calendar rises for GitHub stay off the feed.
pub fn recent(conn: &Connection, since_ms: i64, limit: i64) -> Result<Vec<Value>, ApiError> {
    let mut out = conn
        .prepare(
            "SELECT us.handle, a.kind, a.delta, a.updated_ms FROM activity_days a JOIN users us ON us.id = a.user_id
             WHERE us.public = 1 AND us.handle IS NOT NULL AND a.kind != 'github' AND a.delta > 0 AND a.updated_ms >= ?1
             ORDER BY a.updated_ms DESC LIMIT ?2",
        )?
        .query_map(params![since_ms, limit], |r| {
            Ok(json!({
                "handle": r.get::<_, String>(0)?,
                "kind": r.get::<_, String>(1)?,
                "delta": r.get::<_, i64>(2)?,
                "at_ms": r.get::<_, i64>(3)?,
            }))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let events = conn
        .prepare(
            "SELECT us.handle, e.what, e.n, e.at_ms FROM github_events e JOIN users us ON us.id = e.user_id
             WHERE us.public = 1 AND us.handle IS NOT NULL AND e.at_ms >= ?1
             ORDER BY e.at_ms DESC LIMIT ?2",
        )?
        .query_map(params![since_ms, limit], |r| {
            Ok(json!({
                "handle": r.get::<_, String>(0)?,
                "kind": "github",
                "what": r.get::<_, String>(1)?,
                "delta": r.get::<_, i64>(2)?,
                "at_ms": r.get::<_, i64>(3)?,
            }))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    out.extend(events);
    Ok(out)
}

/// `GET /api/activity`: the caller's link state and daily values for each provider.
pub async fn my_activity(
    State(state): State<Shared>,
    user: SessionUser,
) -> Result<Json<Value>, ApiError> {
    let github_ready = state.config.github_token.is_some();
    let body = state
        .db
        .call(move |conn| {
            let now = now_ms();
            let mut out = serde_json::Map::new();
            for kind in Kind::ALL {
                let link = match kind {
                    Kind::Github => conn
                        .query_row(
                            "SELECT ref, synced_ms, error FROM activity_links WHERE user_id = ?1 AND kind = 'github'",
                            params![user.user_id],
                            |r| {
                                Ok(json!({
                                    "account": r.get::<_, String>(0)?,
                                    "synced_ms": r.get::<_, Option<i64>>(1)?,
                                    "error": r.get::<_, Option<String>>(2)?,
                                }))
                            },
                        )
                        .optional()?,
                    Kind::Wakatime => conn
                        .query_row(
                            "SELECT last_ms, enabled FROM heartbeat_tokens WHERE user_id = ?1",
                            params![user.user_id],
                            |r| {
                                Ok(json!({
                                    "account": "editor plugin",
                                    "synced_ms": r.get::<_, i64>(0)?,
                                    "enabled": r.get::<_, i64>(1)? != 0,
                                    "error": null,
                                }))
                            },
                        )
                        .optional()?,
                };
                let mut part = daily(conn, kind, Scope::User(&user.user_id), now)?;
                part["configured"] = json!(kind != Kind::Github || github_ready);
                part["link"] = link.unwrap_or(Value::Null);
                out.insert(kind.as_str().into(), part);
            }
            Ok(Value::Object(out))
        })
        .await?;
    Ok(Json(body))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logins_follow_github_rules() {
        for ok in ["a", "ada-l", "A1", &"a".repeat(39)] {
            assert!(valid_login(ok), "{ok}");
        }
        for bad in ["", "-a", "a-", "a--b", "a_b", "a b", "a/b", &"a".repeat(40)] {
            assert!(!valid_login(bad), "{bad}");
        }
    }

    #[test]
    fn github_calendar_parses_days_and_reports_missing_users() {
        let ok = json!({ "data": { "user": { "contributionsCollection": { "contributionCalendar": { "weeks": [
            { "contributionDays": [{ "date": "2026-12-01", "contributionCount": 3 }, { "date": "2026-12-02", "contributionCount": 0 }] },
        ] } } } } });
        assert_eq!(
            parse_github(&ok).unwrap(),
            [("2026-12-01".into(), 3), ("2026-12-02".into(), 0)]
        );
        let missing = json!({ "data": { "user": null }, "errors": [{ "type": "NOT_FOUND" }] });
        assert_eq!(parse_github(&missing), Err("GitHub user not found"));
    }
}
