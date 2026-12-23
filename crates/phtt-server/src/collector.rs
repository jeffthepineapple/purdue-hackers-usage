use std::net::SocketAddr;

use axum::body::Bytes;
use axum::extract::rejection::BytesRejection;
use axum::extract::{ConnectInfo, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use phtt_core::consts::MAX_INGEST_BATCH;
use phtt_core::wire::{IngestResponse, PairRequest, PairResponse, SourceHealth, UserInfo};
use phtt_core::UsageRecord;
use rusqlite::params;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::auth::{authenticate_device, bearer_device_token, upsert_user, DeviceAuth};
use crate::error::{ApiError, ApiJson};
use crate::hub::{DeviceEvent, IngestNotice, UsageEvent};
use crate::tokens::{hash_token, new_device_id, new_device_token};
use crate::{now_ms, Shared};

/// Largest token count JavaScript represents exactly.
const MAX_TOKENS: u64 = 1 << 53;
const MAX_FUTURE_MS: i64 = 24 * 3600 * 1000;
const MAX_EVENT_ID: usize = 64;
const MAX_LABEL: usize = 128;
const MAX_DETAIL: usize = 120;

/// `POST /api/pair`: trades a verified ID token for a new device credential.
pub async fn pair(
    State(state): State<Shared>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    ApiJson(req): ApiJson<PairRequest>,
) -> Result<Json<PairResponse>, ApiError> {
    if !state.pair_per_ip.check(&state.client_ip(&headers, peer)) {
        return Err(ApiError::too_many_requests());
    }
    for (field, value, max) in [
        ("device_name", &req.device_name, 64),
        ("platform", &req.platform, 32),
        ("cli_version", &req.cli_version, 32),
    ] {
        let len = value.trim().chars().count();
        if len == 0 || len > max {
            return Err(ApiError::bad_request(format!(
                "{field} must be 1 to {max} characters"
            )));
        }
    }
    let claims = state
        .ids
        .verify(&req.id_token, &state.config.cli_client_id, None)
        .await?;

    let device_token = new_device_token();
    let device_id = new_device_id();
    let token_hash = hash_token(&device_token);
    let id = device_id.clone();
    let user = state
        .db
        .call(move |conn| {
            let tx = conn.transaction()?;
            upsert_user(&tx, &claims.sub, &claims.name)?;
            let now = now_ms();
            tx.execute(
                "INSERT INTO devices(id, user_id, name, platform, cli_version, token_hash, created_ms, last_seen_ms, revoked)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7, 0)",
                params![id, claims.sub, req.device_name.trim(), req.platform.trim(), req.cli_version.trim(), token_hash, now],
            )?;
            let handle: Option<String> = tx.query_row("SELECT handle FROM users WHERE id = ?1", [&claims.sub], |r| r.get(0))?;
            tx.commit()?;
            Ok(UserInfo { id: claims.sub, name: claims.name, handle })
        })
        .await?;
    tracing::info!(device = %device_id, "device paired");
    Ok(Json(PairResponse {
        device_id,
        device_token,
        user,
    }))
}

#[derive(Deserialize)]
struct RawIngest {
    #[serde(default)]
    records: Vec<Value>,
    #[serde(default)]
    sources: Vec<Value>,
}

/// Parses one record, or `None` when it breaks a validation rule in docs/api.md.
/// Unknown agents fail to deserialize and are dropped here too.
fn parse_record(value: Value, now: i64) -> Option<UsageRecord> {
    let r: UsageRecord = serde_json::from_value(value).ok()?;
    let id_ok = !r.event_id.is_empty() && r.event_id.chars().count() <= MAX_EVENT_ID;
    let ts_ok = r.ts_ms >= 0 && r.ts_ms <= now + MAX_FUTURE_MS;
    let tokens_ok = [r.input, r.output, r.cache_read, r.cache_write, r.reasoning]
        .iter()
        .all(|t| t.is_none_or(|t| t <= MAX_TOKENS));
    let labels_ok = [&r.host, &r.provider, &r.model]
        .iter()
        .all(|l| l.as_ref().is_none_or(|l| l.chars().count() <= MAX_LABEL));
    (id_ok && ts_ok && tokens_ok && labels_ok).then_some(r)
}

fn tokens(v: Option<u64>) -> Option<i64> {
    v.map(|v| v as i64)
}

/// `POST /api/ingest`: upserts usage by `(device_id, event_id)` and records source health.
pub async fn ingest(
    State(state): State<Shared>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Result<Json<IngestResponse>, ApiError> {
    if !state.ingest_per_ip.check(&state.client_ip(&headers, peer)) {
        return Err(ApiError::too_many_requests());
    }
    if let Some(token) = bearer_device_token(&headers) {
        if !state.ingest_per_device.check(&hash_token(token)) {
            return Err(ApiError::too_many_requests());
        }
    }
    let device = authenticate_device(&state, &headers).await?;
    let body = body.map_err(|e| ApiError::new(e.status(), e.body_text()))?;
    let raw: RawIngest = serde_json::from_slice(&body)
        .map_err(|e| ApiError::bad_request(format!("invalid body: {e}")))?;
    if raw.records.len() > MAX_INGEST_BATCH {
        return Err(ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            format!("at most {MAX_INGEST_BATCH} records per call"),
        ));
    }
    let now = now_ms();
    let records: Vec<UsageRecord> = raw
        .records
        .into_iter()
        .filter_map(|v| parse_record(v, now))
        .collect();
    let sources: Vec<SourceHealth> = raw
        .sources
        .into_iter()
        .filter_map(|v| serde_json::from_value(v).ok())
        .collect();

    let device_id = device.device_id.clone();
    let records = state
        .db
        .call(move |conn| {
            let tx = conn.transaction()?;
            {
                let mut upsert = tx.prepare_cached(
                    "INSERT INTO usage(device_id, event_id, ts_ms, agent, host, provider, model,
                                       input, output, cache_read, cache_write, reasoning)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
                     ON CONFLICT(device_id, event_id) DO UPDATE SET
                       ts_ms = excluded.ts_ms, agent = excluded.agent, host = excluded.host,
                       provider = excluded.provider, model = excluded.model, input = excluded.input,
                       output = excluded.output, cache_read = excluded.cache_read,
                       cache_write = excluded.cache_write, reasoning = excluded.reasoning",
                )?;
                for r in &records {
                    upsert.execute(params![
                        device_id,
                        r.event_id,
                        r.ts_ms,
                        r.agent.slug(),
                        r.host,
                        r.provider,
                        r.model,
                        tokens(r.input),
                        tokens(r.output),
                        tokens(r.cache_read),
                        tokens(r.cache_write),
                        tokens(r.reasoning),
                    ])?;
                }
                let mut source = tx.prepare_cached(
                    "INSERT INTO sources(device_id, agent, state, last_event_ms, detail, updated_ms)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                     ON CONFLICT(device_id, agent) DO UPDATE SET
                       state = excluded.state,
                       last_event_ms = COALESCE(excluded.last_event_ms, sources.last_event_ms),
                       detail = excluded.detail, updated_ms = excluded.updated_ms",
                )?;
                for s in &sources {
                    let state_slug = json!(s.state);
                    let detail = s
                        .detail
                        .as_ref()
                        .map(|d| d.chars().take(MAX_DETAIL).collect::<String>());
                    source.execute(params![
                        device_id,
                        s.agent.slug(),
                        state_slug.as_str(),
                        s.last_event_ms,
                        detail,
                        now
                    ])?;
                }
            }
            tx.execute(
                "UPDATE devices SET last_seen_ms = ?1 WHERE id = ?2",
                params![now, device_id],
            )?;
            tx.commit()?;
            Ok(records)
        })
        .await?;

    let accepted = records.len();
    let usage = records
        .into_iter()
        .map(|r| UsageEvent {
            agent: r.agent.slug(),
            provider: r.provider,
            model: r.model,
            ts_ms: r.ts_ms,
            input: r.input.unwrap_or(0),
            output: r.output.unwrap_or(0),
            cache_read: r.cache_read.unwrap_or(0),
            cache_write: r.cache_write.unwrap_or(0),
        })
        .collect();
    state.hub.publish(
        &device.user_id,
        IngestNotice {
            usage,
            device: DeviceEvent {
                id: device.device_id,
                last_seen_ms: now,
            },
        },
    );
    Ok(Json(IngestResponse { accepted }))
}

/// `GET /api/ping`.
pub async fn ping(_device: DeviceAuth) -> Json<Value> {
    Json(json!({ "ok": true }))
}

#[derive(Deserialize)]
pub struct PurgeQuery {
    purge: Option<String>,
}

impl PurgeQuery {
    pub fn purge(&self) -> bool {
        self.purge.as_deref() == Some("1")
    }
}

/// `DELETE /api/device`: the calling device revokes itself.
pub async fn delete_device(
    State(state): State<Shared>,
    device: DeviceAuth,
    Query(q): Query<PurgeQuery>,
) -> Result<StatusCode, ApiError> {
    let purge = q.purge();
    state
        .db
        .call(move |conn| {
            let tx = conn.transaction()?;
            tx.execute(
                "UPDATE devices SET revoked = 1 WHERE id = ?1",
                [&device.device_id],
            )?;
            if purge {
                tx.execute(
                    "DELETE FROM usage WHERE device_id = ?1",
                    [&device.device_id],
                )?;
            }
            tx.commit()?;
            Ok(())
        })
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(extra: Value) -> Value {
        let mut base = json!({ "event_id": "e1", "ts_ms": 1_000, "agent": "codex", "input": 5 });
        base.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        base
    }

    #[test]
    fn validation_follows_the_contract() {
        let now = 10_000;
        assert!(parse_record(rec(json!({})), now).is_some());
        assert!(
            parse_record(rec(json!({ "agent": "cursor" })), now).is_none(),
            "unknown agent"
        );
        assert!(parse_record(rec(json!({ "event_id": "x".repeat(65) })), now).is_none());
        assert!(parse_record(rec(json!({ "event_id": "x".repeat(64) })), now).is_some());
        assert!(parse_record(rec(json!({ "event_id": "" })), now).is_none());
        assert!(parse_record(rec(json!({ "ts_ms": now + MAX_FUTURE_MS + 1 })), now).is_none());
        assert!(parse_record(rec(json!({ "ts_ms": now + MAX_FUTURE_MS })), now).is_some());
        assert!(parse_record(rec(json!({ "output": MAX_TOKENS + 1 })), now).is_none());
        assert!(parse_record(rec(json!({ "output": MAX_TOKENS })), now).is_some());
        assert!(parse_record(rec(json!({ "input": -1 })), now).is_none());
    }
}
