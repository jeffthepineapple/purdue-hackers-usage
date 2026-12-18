use std::time::Duration;

use axum::{extract::State, Json};
use rusqlite::params;
use serde::{Deserialize, Serialize};

use crate::{error::ApiError, now_ms, Shared};

const MODELS_URL: &str = "https://openrouter.ai/api/v1/models";
const REFRESH: Duration = Duration::from_secs(6 * 60 * 60);

#[derive(Deserialize)]
struct Catalog {
    data: Vec<Model>,
}

#[derive(Deserialize)]
struct Model {
    id: String,
    canonical_slug: Option<String>,
    pricing: Rates,
}

#[derive(Deserialize)]
struct Rates {
    prompt: String,
    completion: String,
    input_cache_read: Option<String>,
    input_cache_write: Option<String>,
}

#[derive(Serialize)]
struct Price {
    id: String,
    canonical_slug: Option<String>,
    input: f64,
    output: f64,
    cache_read: Option<f64>,
    cache_write: Option<f64>,
}

#[derive(Serialize)]
pub(crate) struct Prices {
    updated_ms: Option<i64>,
    models: Vec<Price>,
}

fn rate(value: &str) -> Option<f64> {
    value
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite() && *v >= 0.0)
}

async fn refresh(state: &Shared, url: &str) -> anyhow::Result<()> {
    let catalog: Catalog = state
        .http
        .get(url)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let prices: Vec<Price> = catalog
        .data
        .into_iter()
        .filter_map(|model| {
            Some(Price {
                id: model.id,
                canonical_slug: model.canonical_slug,
                input: rate(&model.pricing.prompt)?,
                output: rate(&model.pricing.completion)?,
                cache_read: model.pricing.input_cache_read.as_deref().and_then(rate),
                cache_write: model.pricing.input_cache_write.as_deref().and_then(rate),
            })
        })
        .collect();
    anyhow::ensure!(
        !prices.is_empty(),
        "OpenRouter returned no usable model prices"
    );
    state.db.call(move |conn| {
        let tx = conn.transaction()?;
        tx.execute("DELETE FROM model_prices", [])?;
        {
            let mut insert = tx.prepare("INSERT INTO model_prices (id, canonical_slug, input, output, cache_read, cache_write, updated_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)")?;
            let updated = now_ms();
            for p in prices {
                insert.execute(params![p.id, p.canonical_slug, p.input, p.output, p.cache_read, p.cache_write, updated])?;
            }
        }
        tx.commit()?;
        Ok(())
    }).await.map_err(|e| anyhow::anyhow!("{}", e.message))?;
    Ok(())
}

pub(crate) async fn poll_loop(state: Shared) {
    let mut shutdown = state.shutdown.subscribe();
    loop {
        if let Err(error) = refresh(&state, MODELS_URL).await {
            tracing::warn!(%error, "OpenRouter pricing refresh failed; keeping previous snapshot");
        }
        tokio::select! {
            _ = tokio::time::sleep(REFRESH) => {},
            _ = shutdown.changed() => break,
        }
    }
}

pub(crate) async fn list(State(state): State<Shared>) -> Result<Json<Prices>, ApiError> {
    state.db.call(|conn| {
        let mut stmt = conn.prepare("SELECT id, canonical_slug, input, output, cache_read, cache_write, updated_ms FROM model_prices ORDER BY id")?;
        let mut updated_ms = None;
        let models = stmt.query_map([], |r| {
            let updated: i64 = r.get(6)?;
            updated_ms = Some(updated);
            Ok(Price { id: r.get(0)?, canonical_slug: r.get(1)?, input: r.get(2)?, output: r.get(3)?, cache_read: r.get(4)?, cache_write: r.get(5)? })
        })?.collect::<Result<Vec<_>, _>>()?;
        Ok(Json(Prices { updated_ms, models }))
    }).await
}

#[cfg(test)]
mod tests {
    use super::{list, rate, refresh};
    use crate::{AppState, Config, Db};
    use axum::{extract::State, routing::get, Json, Router};
    use serde_json::json;
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    };

    #[tokio::test]
    async fn refresh_persists_prices_and_preserves_them_after_failure() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("prices.db");
        let db = Db::open(&path, 1).unwrap();
        let state = AppState::new(Config::from_lookup(|_| None).unwrap(), db).unwrap();
        let failing = Arc::new(AtomicBool::new(false));
        let app = Router::new().route("/", get(|State(failing): State<Arc<AtomicBool>>| async move {
            if failing.load(Ordering::Relaxed) {
                Json(json!({ "data": [] }))
            } else {
                Json(json!({ "data": [{ "id": "openai/example", "canonical_slug": null,
                    "pricing": { "prompt": "0.000001", "completion": "0.000002", "input_cache_read": "0.0000001" } }] }))
            }
        })).with_state(failing.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        refresh(&state, &url).await.unwrap();
        let Json(prices) = list(State(state.clone())).await.unwrap();
        assert_eq!(prices.models.len(), 1);
        assert_eq!(prices.models[0].id, "openai/example");
        assert_eq!(prices.models[0].cache_write, None);
        assert!(prices.updated_ms.is_some());

        failing.store(true, Ordering::Relaxed);
        assert!(refresh(&state, &url).await.is_err());
        let reopened = Db::open(&path, 1).unwrap();
        let persisted = reopened
            .call(|conn| {
                Ok(conn.query_row(
                    "SELECT input FROM model_prices WHERE id = 'openai/example'",
                    [],
                    |row| row.get::<_, f64>(0),
                )?)
            })
            .await
            .unwrap();
        assert_eq!(persisted, 0.000001);
        server.abort();
    }

    #[test]
    fn accepts_nonnegative_finite_token_rates() {
        assert_eq!(rate("0.000001"), Some(0.000001));
        assert_eq!(rate("0"), Some(0.0));
        for invalid in ["-1", "NaN", "inf", "not-a-number"] {
            assert_eq!(rate(invalid), None);
        }
    }
}
