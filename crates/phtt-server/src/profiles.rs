//! Public member profiles: bio, all-time stats and collectible badges.
//!
//! A profile is private until its owner picks who can see it, whether or not they are on the
//! leaderboard. A profile the caller may not see is a 404, the same as a handle that does not
//! exist. Sections the owner hides are left out of the response, not just off the page.

use axum::extract::{Path, State};
use axum::http::header::CACHE_CONTROL;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use chrono::{Duration as Days, NaiveDate};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::activity::{self, Kind, Scope, HISTORY_DAYS};
use crate::auth::SessionUser;
use crate::error::{ApiError, ApiJson};
use crate::stats::{utc_day, Range, Sums, SUMS, TOTAL};
use crate::{now_ms, Shared};

const MAX_BIO_CHARS: usize = 280;
const MAX_LINK_BYTES: usize = 200;
const MAX_PINS: usize = 4;
const DAY_MS: i64 = 86_400_000;
const HOUR: i64 = 3600;

/// Every badge family with the value each level needs. They are set for people who code with agents
/// daily: tokens, best day, models and commits are scaled from what members used up to December
/// 2026. `agents` is capped by how many agents the collector can read.
const FAMILIES: [(&str, &[i64]); 8] = [
    (
        "tokens",
        &[
            1_000_000_000,
            10_000_000_000,
            50_000_000_000,
            150_000_000_000,
        ],
    ),
    (
        "best_day",
        &[100_000_000, 400_000_000, 1_000_000_000, 2_500_000_000],
    ),
    ("streak", &[14, 45, 120, 365]),
    ("days", &[30, 120, 365, 730]),
    ("models", &[10, 20, 35, 50]),
    ("agents", &[2, 3, 4]),
    ("commits", &[250, 1500, 4000, 10_000]),
    ("coding", &[50 * HOUR, 200 * HOUR, 600 * HOUR, 1500 * HOUR]),
];

/// Trims a bio and checks it. Line breaks are the only control characters allowed.
pub fn parse_bio(input: &str) -> Result<String, ApiError> {
    let bio = input.replace("\r\n", "\n").trim().to_owned();
    if bio.chars().count() > MAX_BIO_CHARS || bio.chars().any(|c| c.is_control() && c != '\n') {
        return Err(ApiError::bad_request(
            "bio must be at most 280 characters with no control characters",
        ));
    }
    Ok(bio)
}

/// Checks a portfolio link. Only http and https pass, so a profile can never carry a script URL.
pub fn parse_link(input: &str) -> Result<String, ApiError> {
    let input = input.trim();
    if input.is_empty() {
        return Ok(String::new());
    }
    let bad = || ApiError::bad_request("link must be a full http or https address");
    let url = reqwest::Url::parse(input).map_err(|_| bad())?;
    let web = matches!(url.scheme(), "http" | "https") && url.has_host();
    let plain = url.username().is_empty() && url.password().is_none();
    if !web || !plain || url.as_str().len() > MAX_LINK_BYTES {
        return Err(bad());
    }
    Ok(url.into())
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Visibility {
    /// Anyone with the address.
    Public,
    /// Anyone signed in.
    Members,
    #[default]
    Private,
}

impl Visibility {
    fn as_str(self) -> &'static str {
        match self {
            Visibility::Public => "public",
            Visibility::Members => "members",
            Visibility::Private => "private",
        }
    }

    /// An unknown stored value is treated as private.
    fn parse(raw: &str) -> Visibility {
        match raw {
            "public" => Visibility::Public,
            "members" => Visibility::Members,
            _ => Visibility::Private,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Accent {
    #[default]
    Yellow,
    Orange,
    Pink,
    Periwinkle,
    Blue,
    Teal,
    Lime,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Section {
    Stats,
    Badges,
    Year,
    Models,
    Agents,
}

/// How the page looks. `sections` lists what is shown, in order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Look {
    accent: Accent,
    sections: Vec<Section>,
    /// Badges shown beside the bio, as `family-level`.
    pins: Vec<String>,
}

impl Default for Look {
    fn default() -> Look {
        use Section::*;
        Look {
            accent: Accent::default(),
            sections: vec![Stats, Badges, Year, Models, Agents],
            pins: Vec::new(),
        }
    }
}

impl Look {
    fn check(&self) -> Result<(), ApiError> {
        let repeated = |i: usize| self.sections[..i].contains(&self.sections[i]);
        if (0..self.sections.len()).any(repeated) {
            return Err(ApiError::bad_request("a section can appear only once"));
        }
        let known = |pin: &String| {
            pin.rsplit_once('-').is_some_and(|(id, level)| {
                FAMILIES.iter().any(|(name, tiers)| {
                    *name == id && (1..=tiers.len()).any(|n| level == n.to_string())
                })
            })
        };
        let unique = (0..self.pins.len()).all(|i| !self.pins[..i].contains(&self.pins[i]));
        if self.pins.len() > MAX_PINS || !unique || !self.pins.iter().all(known) {
            return Err(ApiError::bad_request("pin up to 4 different badges"));
        }
        Ok(())
    }

    fn shows(&self, section: Section) -> bool {
        self.sections.contains(&section)
    }
}

#[derive(Default)]
struct Settings {
    visibility: Visibility,
    bio: String,
    link: String,
    look: Look,
}

fn load(conn: &Connection, user_id: &str) -> rusqlite::Result<Settings> {
    Ok(conn
        .query_row(
            "SELECT visibility, bio, link, look FROM user_profiles WHERE user_id = ?1",
            [user_id],
            |r| {
                Ok(Settings {
                    visibility: Visibility::parse(&r.get::<_, String>(0)?),
                    bio: r.get(1)?,
                    link: r.get(2)?,
                    look: serde_json::from_str(&r.get::<_, String>(3)?).unwrap_or_default(),
                })
            },
        )
        .optional()?
        .unwrap_or_default())
}

#[derive(Deserialize)]
pub struct ProfileUpdate {
    visibility: Visibility,
    bio: String,
    link: String,
    #[serde(flatten)]
    look: Look,
}

/// `PUT /api/me/profile`: replaces the caller's profile settings.
pub async fn update(
    State(state): State<Shared>,
    user: SessionUser,
    ApiJson(body): ApiJson<ProfileUpdate>,
) -> Result<StatusCode, ApiError> {
    let bio = parse_bio(&body.bio)?;
    let link = parse_link(&body.link)?;
    body.look.check()?;
    let look = serde_json::to_string(&body.look).map_err(ApiError::internal)?;
    state
        .db
        .call(move |conn| {
            Ok(conn.execute(
                "INSERT INTO user_profiles(user_id, visibility, bio, link, look) VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(user_id) DO UPDATE SET visibility = excluded.visibility, bio = excluded.bio,
                   link = excluded.link, look = excluded.look",
                params![user.user_id, body.visibility.as_str(), bio, link, look],
            )?)
        })
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// What badges are awarded for. Every value only grows as history is added, so a badge stays
/// earned unless its owner deletes the usage behind it.
#[derive(Default)]
struct Feats {
    tokens: i64,
    best_day: i64,
    longest_streak: i64,
    active_days: i64,
    models: i64,
    agents: i64,
    commits: i64,
    coding_s: i64,
}

fn badges(f: &Feats) -> Vec<Value> {
    FAMILIES
        .iter()
        .map(|(id, tiers)| {
            let value = match *id {
                "tokens" => f.tokens,
                "best_day" => f.best_day,
                "streak" => f.longest_streak,
                "days" => f.active_days,
                "models" => f.models,
                "agents" => f.agents,
                "commits" => f.commits,
                _ => f.coding_s,
            };
            let level = tiers.iter().filter(|t| value >= **t).count();
            json!({ "id": id, "value": value, "tiers": tiers, "level": level })
        })
        .collect()
}

/// `(current, longest)` runs of consecutive days. Today may still be empty without ending a run.
fn streaks(days: &[NaiveDate], today: NaiveDate) -> (i64, i64) {
    let (mut run, mut longest) = (0, 0);
    let mut last: Option<NaiveDate> = None;
    for &day in days {
        run = if last == Some(day - Days::days(1)) {
            run + 1
        } else {
            1
        };
        longest = longest.max(run);
        last = Some(day);
    }
    let alive = last.is_some_and(|d| d >= today - Days::days(1));
    (if alive { run } else { 0 }, longest)
}

/// `GET /api/public/users/{handle}`. The session is optional and decides what is visible, so
/// nothing between here and the browser may keep a copy.
pub async fn show(
    State(state): State<Shared>,
    viewer: Result<SessionUser, ApiError>,
    Path(handle): Path<String>,
) -> Result<Response, ApiError> {
    let viewer = viewer.ok().map(|u| u.user_id);
    let body = state
        .db
        .call(move |conn| profile(conn, &handle, viewer.as_deref()))
        .await?;
    Ok(([(CACHE_CONTROL, "private, no-store")], Json(body)).into_response())
}

fn profile(conn: &mut Connection, handle: &str, viewer: Option<&str>) -> Result<Value, ApiError> {
    let now = now_ms();
    let (user_id, joined_ms, picture) = conn
        .query_row(
            &format!(
                "SELECT us.id, us.created_ms, {} FROM users us WHERE us.handle = ?1",
                crate::picture::url_sql("us.id")
            ),
            [handle],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Option<i64>>(1)?,
                    r.get::<_, Option<String>>(2)?,
                ))
            },
        )
        .optional()?
        .ok_or_else(ApiError::not_found)?;
    let settings = load(conn, &user_id)?;
    let mine = viewer == Some(user_id.as_str());
    let allowed = match settings.visibility {
        Visibility::Public => true,
        Visibility::Members => viewer.is_some(),
        Visibility::Private => mine,
    };
    if !allowed {
        return Err(ApiError::not_found());
    }

    const MINE: &str = "FROM usage u JOIN devices d ON d.id = u.device_id WHERE d.user_id = ?1";
    let (totals, models, agents) = conn.query_row(
        &format!("SELECT {SUMS}, COUNT(DISTINCT u.model), COUNT(DISTINCT u.agent) {MINE}"),
        [&user_id],
        |r| Ok((Sums::read(r, 0)?, r.get::<_, i64>(5)?, r.get::<_, i64>(6)?)),
    )?;
    let days: Vec<(String, i64)> = conn
        .prepare(&format!(
            "SELECT strftime('%Y-%m-%d', u.ts_ms / 1000, 'unixepoch') AS day, {TOTAL} {MINE}
             GROUP BY day ORDER BY day"
        ))?
        .query_map([&user_id], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let by_model = conn
        .prepare(&format!(
            "SELECT u.model, {TOTAL} {MINE} GROUP BY u.model ORDER BY {TOTAL} DESC, u.model LIMIT 5"
        ))?
        .query_map([&user_id], |r| {
            Ok(json!({ "model": r.get::<_, Option<String>>(0)?, "tokens": r.get::<_, i64>(1)? }))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let by_agent = conn
        .prepare(&format!(
            "SELECT u.agent, {TOTAL} {MINE} GROUP BY u.agent ORDER BY {TOTAL} DESC, u.agent"
        ))?
        .query_map([&user_id], |r| {
            Ok(json!({ "agent": r.get::<_, String>(0)?, "tokens": r.get::<_, i64>(1)? }))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let (commits, coding_s): (i64, i64) = conn.query_row(
        "SELECT COALESCE(SUM(CASE WHEN kind = 'github' THEN value END), 0),
                COALESCE(SUM(CASE WHEN kind = 'wakatime' THEN value END), 0)
         FROM activity_days WHERE user_id = ?1",
        [&user_id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    // The place on the default leaderboard: tokens over 30 days, ties broken by handle.
    let rank: Option<i64> = conn
        .query_row(
            &format!(
                "SELECT place FROM (
                    SELECT us.id AS id, ROW_NUMBER() OVER (ORDER BY {TOTAL} DESC, us.handle) AS place
                    FROM usage u JOIN devices d ON d.id = u.device_id JOIN users us ON us.id = d.user_id
                    WHERE us.public = 1 AND us.handle IS NOT NULL AND u.ts_ms >= ?2
                    GROUP BY us.id HAVING {TOTAL} > 0)
                 WHERE id = ?1"
            ),
            params![user_id, Range::Month.since_ms(now)],
            |r| r.get(0),
        )
        .optional()?;

    let used: Vec<NaiveDate> = days
        .iter()
        .filter(|(_, n)| *n > 0)
        .filter_map(|(day, _)| day.parse().ok())
        .collect();
    let (current, longest) = streaks(&used, utc_day(now));
    let feats = Feats {
        tokens: totals.input + totals.output + totals.cache_read + totals.cache_write,
        best_day: days.iter().map(|(_, n)| *n).max().unwrap_or(0),
        longest_streak: longest,
        active_days: used.len() as i64,
        models,
        agents,
        commits,
        coding_s,
    };
    let since_day = utc_day(now - HISTORY_DAYS * DAY_MS).to_string();
    let year: Vec<Value> = days
        .iter()
        .filter(|(day, n)| *day >= since_day && *n > 0)
        .map(|(day, n)| json!({ "day": day, "value": n }))
        .collect();
    let mut activity = serde_json::Map::new();
    for kind in Kind::ALL {
        activity.insert(
            kind.as_str().into(),
            activity::daily(conn, kind, Scope::User(&user_id), now)?["days"].take(),
        );
    }
    activity.insert("tokens".into(), json!(year));

    let mut body = json!({
        "handle": handle,
        "mine": mine,
        "picture": picture,
        "bio": settings.bio,
        "link": settings.link,
        "accent": settings.look.accent,
        "sections": settings.look.sections,
        "pins": settings.look.pins,
        // The day only: the exact time someone signed up is nobody's business.
        "joined_ms": joined_ms.map(|ms| ms - ms.rem_euclid(DAY_MS)),
        "rank": rank,
        "totals": totals,
        "commits": commits,
        "coding_s": coding_s,
        "active_days": feats.active_days,
        "best_day": feats.best_day,
        "streak": { "current": current, "longest": longest },
        "by_model": by_model,
        "by_agent": by_agent,
        "days": activity,
        "badges": badges(&feats),
    });
    if mine {
        // The owner gets everything, so the page can preview a section before it is turned on.
        body["visibility"] = json!(settings.visibility);
    } else {
        redact(&mut body, &settings.look);
    }
    Ok(body)
}

/// Drops what the owner chose not to show.
fn redact(body: &mut Value, look: &Look) {
    let Some(fields) = body.as_object_mut() else {
        return;
    };
    let mut hide = |section, keys: &[&str]| {
        if !look.shows(section) {
            for key in keys {
                fields.remove(*key);
            }
        }
    };
    hide(
        Section::Stats,
        &[
            "rank",
            "totals",
            "commits",
            "coding_s",
            "active_days",
            "best_day",
            "streak",
        ],
    );
    hide(Section::Badges, &["badges", "pins"]);
    hide(Section::Year, &["days"]);
    hide(Section::Models, &["by_model"]);
    hide(Section::Agents, &["by_agent"]);
    // Progress toward a badge would give the hidden stats away. The level alone stays.
    if !look.shows(Section::Stats) {
        for badge in fields
            .get_mut("badges")
            .and_then(Value::as_array_mut)
            .into_iter()
            .flatten()
        {
            badge["value"] = Value::Null;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dates(days: &[&str]) -> Vec<NaiveDate> {
        days.iter().map(|d| d.parse().unwrap()).collect()
    }

    #[test]
    fn a_streak_survives_an_empty_today_but_not_an_empty_yesterday() {
        let days = dates(&[
            "2026-11-28",
            "2026-11-29",
            "2026-11-30",
            "2026-12-08",
            "2026-12-09",
        ]);
        let on = |today: &str| streaks(&days, today.parse().unwrap());
        assert_eq!(on("2026-12-09"), (2, 3));
        assert_eq!(on("2026-12-10"), (2, 3));
        assert_eq!(on("2026-12-11"), (0, 3));
        assert_eq!(streaks(&[], "2026-12-11".parse().unwrap()), (0, 0));
    }

    #[test]
    fn badge_levels_count_the_tiers_reached() {
        let level = |streak| {
            let all = badges(&Feats {
                longest_streak: streak,
                ..Feats::default()
            });
            let badge = all.iter().find(|b| b["id"] == "streak").unwrap();
            badge["level"].as_u64().unwrap()
        };
        assert_eq!([13, 14, 45, 364, 365, 999].map(level), [0, 1, 2, 3, 4, 4]);
    }

    #[test]
    fn looks_reject_repeats_and_unknown_badges() {
        let look = |pins: &[&str]| Look {
            pins: pins.iter().map(|p| p.to_string()).collect(),
            ..Look::default()
        };
        assert!(look(&["streak-2", "best_day-4", "agents-3"])
            .check()
            .is_ok());
        for bad in [
            &["agents-4"][..],
            &["streak-0"],
            &["streak-02"],
            &["nope-1"],
            &["streak"],
            &["days-1", "days-1"],
            &["days-1", "days-2", "days-3", "days-4", "tokens-1"],
        ] {
            assert!(look(bad).check().is_err(), "{bad:?}");
        }
        let twice = Look {
            sections: vec![Section::Year, Section::Year],
            ..Look::default()
        };
        assert!(twice.check().is_err());
    }

    #[test]
    fn links_must_be_plain_web_addresses() {
        assert_eq!(parse_link(" https://ada.dev ").unwrap(), "https://ada.dev/");
        assert_eq!(parse_link("").unwrap(), "");
        let long = format!("https://ada.dev/{}", "a".repeat(200));
        for bad in [
            "javascript:alert(1)",
            "data:text/html,x",
            "ada.dev",
            "https://bank.com@evil.dev",
            &long,
        ] {
            assert!(parse_link(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn bios_are_trimmed_and_bounded() {
        assert_eq!(parse_bio("  hi\r\nthere \n").unwrap(), "hi\nthere");
        assert!(parse_bio(&"é".repeat(280)).is_ok());
        assert!(parse_bio(&"a".repeat(281)).is_err());
        assert!(parse_bio("a\u{7}b").is_err());
    }
}
