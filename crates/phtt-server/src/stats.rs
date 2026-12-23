use std::collections::BTreeMap;

use axum::extract::{Query, State};
use axum::http::header::CACHE_CONTROL;
use axum::response::{IntoResponse, Response};
use axum::Json;
use chrono::{DateTime, Duration as Days, NaiveDate};
use phtt_core::Agent;
use rusqlite::{named_params, params, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::auth::SessionUser;
use crate::error::ApiError;
use crate::{now_ms, Shared};

const DAY_MS: i64 = 86_400_000;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Range {
    Day,
    Week,
    Month,
    All,
}

impl Range {
    pub(crate) fn parse(raw: Option<&str>) -> Result<Range, ApiError> {
        match raw.unwrap_or("30d") {
            "24h" => Ok(Range::Day),
            "7d" => Ok(Range::Week),
            "30d" => Ok(Range::Month),
            "all" => Ok(Range::All),
            _ => Err(ApiError::bad_request("range must be 24h, 7d, 30d, or all")),
        }
    }

    pub(crate) fn name(self) -> &'static str {
        match self {
            Range::Day => "24h",
            Range::Week => "7d",
            Range::Month => "30d",
            Range::All => "all",
        }
    }

    /// `24h` is a rolling window. `7d` and `30d` start at UTC midnight so they hold exactly
    /// 7 or 30 whole `by_day` buckets, today included.
    pub(crate) fn since_ms(self, now: i64) -> i64 {
        let midnight = now - now.rem_euclid(DAY_MS);
        match self {
            Range::Day => now - DAY_MS,
            Range::Week => midnight - 6 * DAY_MS,
            Range::Month => midnight - 29 * DAY_MS,
            Range::All => 0,
        }
    }
}

/// Token sums for one bucket. A NULL field counts as 0; `requests` counts records.
#[derive(Debug, Default, Clone, PartialEq, Serialize)]
pub(crate) struct Sums {
    pub(crate) input: i64,
    pub(crate) output: i64,
    pub(crate) cache_read: i64,
    pub(crate) cache_write: i64,
    pub(crate) requests: i64,
}

pub(crate) const SUMS: &str =
    "COALESCE(SUM(u.input), 0), COALESCE(SUM(u.output), 0), COALESCE(SUM(u.cache_read), 0),
    COALESCE(SUM(u.cache_write), 0), COUNT(*)";
pub(crate) const TOTAL: &str =
    "COALESCE(SUM(u.input), 0) + COALESCE(SUM(u.output), 0) + COALESCE(SUM(u.cache_read), 0)
    + COALESCE(SUM(u.cache_write), 0)";
/// The caller's rows in range, with optional filters. A NULL filter matches everything.
const SCOPE: &str = "FROM usage u JOIN devices d ON d.id = u.device_id
    WHERE d.user_id = :user AND u.ts_ms >= :since
      AND (:agent IS NULL OR u.agent = :agent)
      AND (:model IS NULL OR u.model = :model)
      AND (:device IS NULL OR u.device_id = :device)";

impl Sums {
    pub(crate) fn read(r: &Row, at: usize) -> rusqlite::Result<Sums> {
        Ok(Sums {
            input: r.get(at)?,
            output: r.get(at + 1)?,
            cache_read: r.get(at + 2)?,
            cache_write: r.get(at + 3)?,
            requests: r.get(at + 4)?,
        })
    }
}

#[derive(Serialize)]
struct Totals {
    #[serde(flatten)]
    sums: Sums,
    reasoning: i64,
}

#[derive(Serialize)]
pub(crate) struct DayRow {
    pub(crate) day: String,
    #[serde(flatten)]
    pub(crate) sums: Sums,
}

/// Usage in one UTC hour of the day, summed over the whole range. Only hours with usage appear.
#[derive(Serialize)]
struct HourRow {
    hour: i64,
    #[serde(flatten)]
    sums: Sums,
}

#[derive(Serialize)]
struct AgentRow {
    agent: String,
    #[serde(flatten)]
    sums: Sums,
}

#[derive(Serialize)]
struct ModelRow {
    provider: Option<String>,
    model: Option<String>,
    agent: String,
    #[serde(flatten)]
    sums: Sums,
}

#[derive(Serialize)]
struct HostRow {
    host: Option<String>,
    #[serde(flatten)]
    sums: Sums,
}

#[derive(Serialize)]
struct Stats {
    range: &'static str,
    since_ms: i64,
    totals: Totals,
    by_day: Vec<DayRow>,
    by_hour: Vec<HourRow>,
    by_agent: Vec<AgentRow>,
    by_model: Vec<ModelRow>,
    by_host: Vec<HostRow>,
}

#[derive(Deserialize)]
pub struct StatsQuery {
    range: Option<String>,
    agent: Option<String>,
    model: Option<String>,
    device: Option<String>,
}

pub(crate) fn utc_day(ms: i64) -> NaiveDate {
    DateTime::from_timestamp_millis(ms)
        .map(|t| t.date_naive())
        .unwrap_or_default()
}

/// Every UTC day from `since_ms` through `now`, merged with the days that had usage.
pub(crate) fn zero_filled(since_ms: i64, now: i64, rows: Vec<DayRow>) -> Vec<DayRow> {
    let mut days: BTreeMap<String, Sums> = BTreeMap::new();
    let (mut day, last) = (utc_day(since_ms), utc_day(now));
    while day <= last {
        days.insert(day.to_string(), Sums::default());
        day += Days::days(1);
    }
    for row in rows {
        days.insert(row.day, row.sums);
    }
    days.into_iter()
        .map(|(day, sums)| DayRow { day, sums })
        .collect()
}

pub async fn stats(
    State(state): State<Shared>,
    user: SessionUser,
    Query(q): Query<StatsQuery>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let range = Range::parse(q.range.as_deref())?;
    let nonempty = |v: Option<String>| v.filter(|v| !v.is_empty());
    let agent = nonempty(q.agent);
    if agent
        .as_deref()
        .is_some_and(|a| Agent::from_slug(a).is_none())
    {
        return Err(ApiError::bad_request("unknown agent"));
    }
    let model = nonempty(q.model);
    let device = nonempty(q.device);
    let now = now_ms();
    let since = range.since_ms(now);

    let stats = state
        .db
        .call(move |conn| {
            if let Some(device) = &device {
                let owned = conn
                    .query_row(
                        "SELECT 1 FROM devices WHERE id = ?1 AND user_id = ?2",
                        [device, &user.user_id],
                        |_| Ok(()),
                    )
                    .optional()?;
                if owned.is_none() {
                    return Err(ApiError::not_found());
                }
            }
            let params = named_params! {
                ":user": user.user_id, ":since": since, ":agent": agent, ":model": model, ":device": device,
            };
            let totals = conn.query_row(
                &format!("SELECT {SUMS}, COALESCE(SUM(u.reasoning), 0) {SCOPE}"),
                params,
                |r| Ok(Totals { sums: Sums::read(r, 0)?, reasoning: r.get(5)? }),
            )?;
            let by_day = conn
                .prepare(&format!(
                    "SELECT strftime('%Y-%m-%d', u.ts_ms / 1000, 'unixepoch') AS day, {SUMS} {SCOPE}
                     GROUP BY day ORDER BY day"
                ))?
                .query_map(params, |r| Ok(DayRow { day: r.get(0)?, sums: Sums::read(r, 1)? }))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let by_hour = conn
                .prepare(&format!(
                    "SELECT CAST(strftime('%H', u.ts_ms / 1000, 'unixepoch') AS INTEGER) AS hour, {SUMS} {SCOPE}
                     GROUP BY hour ORDER BY hour"
                ))?
                .query_map(params, |r| Ok(HourRow { hour: r.get(0)?, sums: Sums::read(r, 1)? }))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let by_agent = conn
                .prepare(&format!("SELECT u.agent, {SUMS} {SCOPE} GROUP BY u.agent ORDER BY {TOTAL} DESC, u.agent"))?
                .query_map(params, |r| Ok(AgentRow { agent: r.get(0)?, sums: Sums::read(r, 1)? }))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let by_model = conn
                .prepare(&format!(
                    "SELECT u.provider, u.model, u.agent, {SUMS} {SCOPE}
                     GROUP BY u.provider, u.model, u.agent
                     ORDER BY {TOTAL} DESC, u.provider, u.model, u.agent LIMIT 200"
                ))?
                .query_map(params, |r| {
                    Ok(ModelRow { provider: r.get(0)?, model: r.get(1)?, agent: r.get(2)?, sums: Sums::read(r, 3)? })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let by_host = conn
                .prepare(&format!("SELECT u.host, {SUMS} {SCOPE} GROUP BY u.host ORDER BY {TOTAL} DESC, u.host"))?
                .query_map(params, |r| Ok(HostRow { host: r.get(0)?, sums: Sums::read(r, 1)? }))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(Stats {
                range: range.name(),
                since_ms: since,
                by_day: if range == Range::All { by_day } else { zero_filled(since, now, by_day) },
                totals,
                by_hour,
                by_agent,
                by_model,
                by_host,
            })
        })
        .await?;
    Ok(Json(
        serde_json::to_value(stats).map_err(ApiError::internal)?,
    ))
}

#[derive(Deserialize)]
pub struct LeaderboardQuery {
    range: Option<String>,
    by: Option<String>,
}

/// `GET /api/leaderboard`: public users with a handle, top 100 by tokens, coding time or commits.
/// Every entry carries all three so the page can switch without refetching.
pub async fn leaderboard(
    State(state): State<Shared>,
    Query(q): Query<LeaderboardQuery>,
) -> Result<Response, ApiError> {
    let range = Range::parse(q.range.as_deref())?;
    if range == Range::Day {
        return Err(ApiError::bad_request("range must be 7d, 30d, or all"));
    }
    let by = match q.by.as_deref() {
        None | Some("tokens") => "total",
        Some("coding") => "coding_s",
        Some("commits") => "commits",
        Some(_) => {
            return Err(ApiError::bad_request(
                "by must be tokens, coding, or commits",
            ))
        }
    };
    let now = now_ms();
    let since = range.since_ms(now);
    let since_day = utc_day(since).to_string();
    let picture = crate::picture::url_sql("us.id");
    let entries = state
        .db
        .call(move |conn| {
            let rows = conn
                .prepare(&format!(
                    "SELECT us.handle, COALESCE(t.total, 0) AS total, COALESCE(t.input, 0), COALESCE(t.output, 0),
                            COALESCE(t.cache_read, 0), COALESCE(t.cache_write, 0),
                            {picture},
                            COALESCE(a.coding_s, 0) AS coding_s, COALESCE(a.commits, 0) AS commits,
                            CASE WHEN p.visibility IN ('public', 'members') THEN p.visibility END
                     FROM users us
                     LEFT JOIN user_profiles p ON p.user_id = us.id
                     LEFT JOIN (
                        SELECT d.user_id AS uid, {TOTAL} AS total,
                               COALESCE(SUM(u.input), 0) AS input, COALESCE(SUM(u.output), 0) AS output,
                               COALESCE(SUM(u.cache_read), 0) AS cache_read, COALESCE(SUM(u.cache_write), 0) AS cache_write
                        FROM usage u JOIN devices d ON d.id = u.device_id
                        WHERE u.ts_ms >= ?1 GROUP BY d.user_id) t ON t.uid = us.id
                     LEFT JOIN (
                        SELECT user_id AS uid,
                               COALESCE(SUM(CASE WHEN kind = 'wakatime' THEN value END), 0) AS coding_s,
                               COALESCE(SUM(CASE WHEN kind = 'github' THEN value END), 0) AS commits
                        FROM activity_days WHERE day >= ?2 GROUP BY user_id) a ON a.uid = us.id
                     WHERE us.public = 1 AND us.handle IS NOT NULL AND {by} > 0
                     ORDER BY {by} DESC, us.handle LIMIT 100"
                ))?
                .query_map(params![since, since_day], |r| {
                    Ok(json!({
                        "handle": r.get::<_, String>(0)?,
                        "total": r.get::<_, i64>(1)?,
                        "input": r.get::<_, i64>(2)?,
                        "output": r.get::<_, i64>(3)?,
                        "cache_read": r.get::<_, i64>(4)?,
                        "cache_write": r.get::<_, i64>(5)?,
                        "picture": r.get::<_, Option<String>>(6)?,
                        "coding_s": r.get::<_, i64>(7)?,
                        "commits": r.get::<_, i64>(8)?,
                        "profile": r.get::<_, Option<String>>(9)?,
                    }))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .await?;
    let body = Json(
        json!({ "range": range.name(), "by": q.by.as_deref().unwrap_or("tokens"), "entries": entries }),
    );
    Ok(([(CACHE_CONTROL, "public, max-age=30")], body).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOON_DEC_10: i64 = 1_796_904_000_000; // 2026-12-10T12:00:00Z

    #[test]
    fn calendar_ranges_start_at_utc_midnight() {
        let midnight = NOON_DEC_10 - DAY_MS / 2;
        assert_eq!(Range::Week.since_ms(NOON_DEC_10), midnight - 6 * DAY_MS);
        assert_eq!(Range::Month.since_ms(NOON_DEC_10), midnight - 29 * DAY_MS);
        assert_eq!(Range::Day.since_ms(NOON_DEC_10), NOON_DEC_10 - DAY_MS);
        assert_eq!(utc_day(NOON_DEC_10).to_string(), "2026-12-10");
    }

    #[test]
    fn zero_fill_covers_every_day_in_order() {
        let since = Range::Week.since_ms(NOON_DEC_10);
        let rows = vec![DayRow {
            day: "2026-12-06".into(),
            sums: Sums {
                input: 3,
                requests: 1,
                ..Sums::default()
            },
        }];
        let days = zero_filled(since, NOON_DEC_10, rows);
        let names: Vec<&str> = days.iter().map(|d| d.day.as_str()).collect();
        assert_eq!(
            names,
            [
                "2026-12-04",
                "2026-12-05",
                "2026-12-06",
                "2026-12-07",
                "2026-12-08",
                "2026-12-09",
                "2026-12-10"
            ]
        );
        assert_eq!(days[2].sums.input, 3);
        assert_eq!(days[3].sums, Sums::default());
    }
}
