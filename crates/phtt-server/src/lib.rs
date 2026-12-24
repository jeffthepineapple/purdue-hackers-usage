//! Purdue Hackers Usage server: pairs collectors through Purdue Hackers ID, ingests token usage,
//! and serves the dashboard and its API. The HTTP contract is `docs/api.md`.

use std::future::Future;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::DefaultBodyLimit;
use axum::http::{HeaderMap, Request};
use axum::routing::{delete, get, post, put};
use axum::Router;
use tokio::net::TcpListener;
use tokio::sync::watch;
use tower_http::compression::predicate::{NotForContentType, Predicate};
use tower_http::compression::{CompressionLayer, DefaultPredicate};
use tower_http::trace::{DefaultOnResponse, TraceLayer};
use tracing::Level;

mod activity;
mod auth;
mod collector;
pub mod config;
mod dashboard;
pub mod db;
mod error;
mod gh_events;
mod heartbeat;
mod hub;
mod idtoken;
mod picture;
mod pricing;
mod profiles;
mod public;
mod ratelimit;
mod stats;
mod tokens;
mod web;

pub use config::Config;
pub use db::Db;

use hub::Hub;
use idtoken::IdVerifier;
use ratelimit::RateLimiter;

pub type Shared = Arc<AppState>;

pub struct AppState {
    config: Config,
    db: Db,
    http: reqwest::Client,
    ids: IdVerifier,
    hub: Hub,
    pair_per_ip: RateLimiter,
    ingest_per_ip: RateLimiter,
    ingest_per_device: RateLimiter,
    /// Flips to true at shutdown so long-lived SSE streams end and graceful shutdown completes.
    shutdown: watch::Sender<bool>,
}

impl AppState {
    pub fn new(config: Config, db: Db) -> anyhow::Result<Shared> {
        let http = reqwest::Client::builder()
            .user_agent(concat!("phtt-server/", env!("CARGO_PKG_VERSION")))
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(15))
            .build()?;
        Ok(Arc::new(AppState {
            ids: IdVerifier::new(&config.id_issuer, http.clone()),
            config,
            db,
            http,
            hub: Hub::default(),
            pair_per_ip: RateLimiter::new(20, 20),
            ingest_per_ip: RateLimiter::new(600, 3000),
            ingest_per_device: RateLimiter::new(120, 600),
            shutdown: watch::channel(false).0,
        }))
    }

    /// Caller address for rate limiting.
    fn client_ip(&self, headers: &HeaderMap, peer: SocketAddr) -> String {
        self.config
            .client_ip_header
            .as_deref()
            .and_then(|name| headers.get(name))
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.split(',').next())
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| peer.ip().to_string())
    }
}

pub fn router(state: Shared) -> Router {
    let mut auth_routes = Router::new()
        .route("/auth/login", get(auth::login))
        .route("/auth/callback", get(auth::callback))
        .route("/auth/logout", post(auth::logout));
    if state.config.dev_login {
        auth_routes = auth_routes.route("/auth/dev-login", post(auth::dev_login));
    }

    Router::new()
        .route("/healthz", get(web::healthz))
        .route("/oauth/web.json", get(auth::client_metadata))
        .route("/oauth/cli.json", get(auth::cli_client_metadata))
        .merge(auth_routes)
        .route("/api/pair", post(collector::pair))
        .route(
            "/api/ingest",
            post(collector::ingest).layer(DefaultBodyLimit::max(1024 * 1024)),
        )
        .route("/api/ping", get(collector::ping))
        .route("/api/device", delete(collector::delete_device))
        .route("/api/me", get(dashboard::me).patch(dashboard::update_me).delete(dashboard::delete_me))
        .route(
            "/api/me/picture",
            put(picture::upload)
                .delete(picture::remove)
                .layer(DefaultBodyLimit::max(picture::MAX_BYTES)),
        )
        .route("/api/me/profile", put(profiles::update))
        .route("/api/public/picture/{id}", get(picture::show))
        .route("/api/devices", get(dashboard::devices))
        .route("/api/devices/{id}", delete(dashboard::delete_device).patch(dashboard::update_device))
        .route("/api/stream", get(dashboard::stream))
        .route("/api/stats", get(stats::stats))
        .route("/api/activity", get(activity::my_activity))
        .route("/api/coding", get(heartbeat::status).patch(heartbeat::set_enabled))
        .route("/api/coding/users/current/heartbeats", post(heartbeat::single))
        .route("/api/coding/users/current/heartbeats.bulk", post(heartbeat::bulk))
        .route("/api/leaderboard", get(stats::leaderboard))
        .route("/api/public/users/{handle}", get(profiles::show))
        .route("/api/public/live", get(public::live))
        .route("/api/public/summary", get(public::summary))
        .route("/api/public/activity", get(public::activity_days))
        .route("/api/prices", get(pricing::list))
        .fallback(web::fallback)
        .layer(axum::middleware::map_response(web::security_headers))
        // woff2 is compressed already.
        .layer(CompressionLayer::new().compress_when(
            DefaultPredicate::new().and(NotForContentType::const_new("font/")),
        ))
        .layer(
            TraceLayer::new_for_http()
                // Path only: query strings carry OAuth codes and state.
                .make_span_with(|req: &Request<_>| {
                    tracing::info_span!("http", method = %req.method(), path = %req.uri().path())
                })
                .on_response(DefaultOnResponse::new().level(Level::INFO)),
        )
        .with_state(state)
}

/// Serves until `signal` resolves, then ends open streams and drains in-flight requests.
pub async fn serve(
    listener: TcpListener,
    state: Shared,
    signal: impl Future<Output = ()> + Send + 'static,
) -> std::io::Result<()> {
    let app = router(state.clone());
    tokio::spawn(activity::poll_loop(state.clone()));
    tokio::spawn(gh_events::poll_loop(state.clone()));
    tokio::spawn(pricing::poll_loop(state.clone()));
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(async move {
        signal.await;
        state.shutdown.send_replace(true);
    })
    .await
}

pub(crate) fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}
