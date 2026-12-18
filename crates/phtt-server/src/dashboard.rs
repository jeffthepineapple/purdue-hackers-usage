use std::collections::HashMap;
use std::convert::Infallible;
use std::time::Duration;

use axum::extract::{Path, Query, State};
use axum::http::header::SET_COOKIE;
use axum::http::StatusCode;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::Json;
use futures_util::stream::{self, Stream, StreamExt};
use rusqlite::{params, Connection, ErrorCode};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio_stream::wrappers::BroadcastStream;

use crate::activity::{self, Kind};
use crate::auth::{SessionUser, SESSION_COOKIE};
use crate::collector::PurgeQuery;
use crate::error::{ApiError, ApiJson};
use crate::tokens::set_cookie;
use crate::Shared;

/// The `GET /api/me` body for `user_id`.
pub fn load_me(conn: &Connection, user_id: &str) -> rusqlite::Result<Value> {
    conn.query_row(
        "SELECT id, name, handle, public FROM users WHERE id = ?1",
        [user_id],
        |r| {
            Ok(json!({ "user": {
                "id": r.get::<_, String>(0)?,
                "name": r.get::<_, Option<String>>(1)?.unwrap_or_default(),
                "handle": r.get::<_, Option<String>>(2)?,
                "public": r.get::<_, i64>(3)? != 0,
            }}))
        },
    )
    .and_then(|mut me| {
        for (kind, label) in crate::activity::links(conn, user_id)? {
            me["user"][kind.as_str()] = json!(label);
        }
        Ok(me)
    })
}

pub async fn me(State(state): State<Shared>, user: SessionUser) -> Result<Json<Value>, ApiError> {
    Ok(Json(
        state
            .db
            .call(move |conn| Ok(load_me(conn, &user.user_id)?))
            .await?,
    ))
}

#[derive(Deserialize)]
pub struct MeUpdate {
    public: Option<bool>,
    handle: Option<String>,
    /// A GitHub login to link, or an empty string to unlink.
    github: Option<String>,
    /// A WakaTime embeddable JSON link to link, or an empty string to unlink.
    wakatime: Option<String>,
}

fn valid_handle(handle: &str) -> bool {
    (2..=32).contains(&handle.len())
        && handle
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

pub async fn update_me(
    State(state): State<Shared>,
    user: SessionUser,
    ApiJson(body): ApiJson<MeUpdate>,
) -> Result<Json<Value>, ApiError> {
    if let Some(handle) = &body.handle {
        if !valid_handle(handle) {
            return Err(ApiError::bad_request(
                "handle must be 2 to 32 characters of a-z, 0-9, - and _",
            ));
        }
    }
    let mut linking = Vec::new();
    for (kind, input) in [
        (Kind::Github, &body.github),
        (Kind::Wakatime, &body.wakatime),
    ] {
        if let Some(input) = input {
            linking.push((kind, activity::parse_input(&state, kind, input)?));
        }
    }
    let user_id = user.user_id.clone();
    let (me, relinked) = state
        .db
        .call(move |conn| {
            let tx = conn.transaction()?;
            let mut relinked = false;
            for (kind, stored) in &linking {
                relinked |= activity::set_link(&tx, &user.user_id, *kind, stored)?;
            }
            if let Some(public) = body.public {
                tx.execute(
                    "UPDATE users SET public = ?1 WHERE id = ?2",
                    params![public as i64, user.user_id],
                )?;
            }
            if let Some(handle) = &body.handle {
                match tx.execute(
                    "UPDATE users SET handle = ?1 WHERE id = ?2",
                    params![handle, user.user_id],
                ) {
                    Err(rusqlite::Error::SqliteFailure(e, _))
                        if e.code == ErrorCode::ConstraintViolation =>
                    {
                        return Err(ApiError::new(StatusCode::CONFLICT, "that handle is taken"));
                    }
                    other => other?,
                };
            }
            let me = load_me(&tx, &user.user_id)?;
            tx.commit()?;
            Ok((me, relinked))
        })
        .await?;
    if relinked {
        tokio::spawn(activity::sync_user(state.clone(), user_id));
    }
    Ok(Json(me))
}

/// `DELETE /api/me`: devices, usage, sources, and sessions go with the user by cascade.
pub async fn delete_me(
    State(state): State<Shared>,
    user: SessionUser,
) -> Result<Response, ApiError> {
    state
        .db
        .call(move |conn| Ok(conn.execute("DELETE FROM users WHERE id = ?1", [&user.user_id])?))
        .await?;
    let clear = set_cookie(SESSION_COOKIE, "", "/", 0, state.config.secure_cookies());
    Ok((StatusCode::NO_CONTENT, [(SET_COOKIE, clear)]).into_response())
}

pub async fn devices(
    State(state): State<Shared>,
    user: SessionUser,
) -> Result<Json<Value>, ApiError> {
    let devices = state
        .db
        .call(move |conn| {
            let mut sources: HashMap<String, Vec<Value>> = HashMap::new();
            let mut stmt = conn.prepare(
                "SELECT s.device_id, s.agent, s.state, s.last_event_ms, s.detail
                 FROM sources s JOIN devices d ON d.id = s.device_id
                 WHERE d.user_id = ?1 ORDER BY s.agent",
            )?;
            let rows = stmt.query_map([&user.user_id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    json!({
                        "agent": r.get::<_, String>(1)?,
                        "state": r.get::<_, String>(2)?,
                        "last_event_ms": r.get::<_, Option<i64>>(3)?,
                        "detail": r.get::<_, Option<String>>(4)?,
                    }),
                ))
            })?;
            for row in rows {
                let (device_id, source) = row?;
                sources.entry(device_id).or_default().push(source);
            }
            let mut stmt = conn.prepare(
                "SELECT d.id, d.name, d.platform, d.cli_version, d.created_ms, d.last_seen_ms, d.revoked, n.nickname
                 FROM devices d LEFT JOIN device_nicknames n ON n.device_id = d.id
                 WHERE d.user_id = ?1 ORDER BY d.revoked, d.created_ms DESC",
            )?;
            let devices = stmt
                .query_map([&user.user_id], |r| {
                    let id: String = r.get(0)?;
                    Ok(json!({
                        "sources": sources.remove(&id).unwrap_or_default(),
                        "id": id,
                        "name": r.get::<_, Option<String>>(1)?,
                        "nickname": r.get::<_, Option<String>>(7)?,
                        "platform": r.get::<_, Option<String>>(2)?,
                        "cli_version": r.get::<_, Option<String>>(3)?,
                        "created_ms": r.get::<_, Option<i64>>(4)?,
                        "last_seen_ms": r.get::<_, Option<i64>>(5)?,
                        "revoked": r.get::<_, Option<i64>>(6)?.unwrap_or(0) != 0,
                    }))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(devices)
        })
        .await?;
    Ok(Json(json!({ "devices": devices })))
}

#[derive(Deserialize)]
pub struct DeviceUpdate {
    nickname: String,
}

pub async fn update_device(
    State(state): State<Shared>,
    user: SessionUser,
    Path(id): Path<String>,
    ApiJson(body): ApiJson<DeviceUpdate>,
) -> Result<StatusCode, ApiError> {
    let nickname = body.nickname.trim().to_owned();
    if nickname.chars().count() > 80 || nickname.chars().any(char::is_control) {
        return Err(ApiError::bad_request(
            "nickname must be at most 80 characters with no control characters",
        ));
    }
    state
        .db
        .call(move |conn| {
            let tx = conn.transaction()?;
            let owned: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM devices WHERE id = ?1 AND user_id = ?2)",
                params![id, user.user_id],
                |row| row.get(0),
            )?;
            if !owned {
                return Err(ApiError::not_found());
            }
            if nickname.is_empty() {
                tx.execute("DELETE FROM device_nicknames WHERE device_id = ?1", [&id])?;
            } else {
                tx.execute(
                    "INSERT INTO device_nicknames(device_id, nickname) VALUES (?1, ?2)
                 ON CONFLICT(device_id) DO UPDATE SET nickname = excluded.nickname",
                    params![id, nickname],
                )?;
            }
            tx.commit()?;
            Ok(())
        })
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `DELETE /api/devices/{id}`: revokes one of the caller's devices, optionally purging its usage.
pub async fn delete_device(
    State(state): State<Shared>,
    user: SessionUser,
    Path(id): Path<String>,
    Query(q): Query<PurgeQuery>,
) -> Result<StatusCode, ApiError> {
    let purge = q.purge();
    state
        .db
        .call(move |conn| {
            let tx = conn.transaction()?;
            let owned = tx.execute(
                "UPDATE devices SET revoked = 1 WHERE id = ?1 AND user_id = ?2",
                params![id, user.user_id],
            )?;
            if owned == 0 {
                return Err(ApiError::not_found());
            }
            if purge {
                tx.execute("DELETE FROM usage WHERE device_id = ?1", [&id])?;
            }
            tx.commit()?;
            Ok(())
        })
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /api/stream`: live `usage` and `device` events for the signed-in user.
pub async fn stream(
    State(state): State<Shared>,
    user: SessionUser,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let notices = BroadcastStream::new(state.hub.subscribe(&user.user_id));
    let mut shutdown = state.shutdown.subscribe();
    let events = notices
        // A lagging dashboard skips the missed batch; it refetches stats on its own schedule.
        .filter_map(|n| async move { n.ok() })
        .flat_map(|notice| {
            let mut events: Vec<Result<Event, Infallible>> = notice
                .usage
                .iter()
                .filter_map(|u| Event::default().event("usage").json_data(u).ok())
                .map(Ok)
                .collect();
            events.extend(
                Event::default()
                    .event("device")
                    .json_data(&notice.device)
                    .ok()
                    .map(Ok),
            );
            stream::iter(events)
        })
        .take_until(async move {
            let _ = shutdown.wait_for(|stop| *stop).await;
        });
    Sse::new(events).keep_alive(
        KeepAlive::new()
            .interval(Duration::from_secs(20))
            .text(" keepalive"),
    )
}

#[cfg(test)]
mod tests {
    use super::valid_handle;

    #[test]
    fn handle_rules() {
        for ok in ["ad", "ada-lovelace_1", &"a".repeat(32)] {
            assert!(valid_handle(ok), "{ok}");
        }
        for bad in ["a", "Ada", "ada lovelace", "ada!", &"a".repeat(33), "äda"] {
            assert!(!valid_handle(bad), "{bad}");
        }
    }
}
