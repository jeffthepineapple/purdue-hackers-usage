//! `phtt run`: watch, scan, and upload until stopped.

pub mod hook;

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::Result;
use notify::Watcher;
use tokio::time::Instant;

use crate::api::Api;
use crate::config::{Config, Credentials};
use crate::engine::{self, ScanOptions, ScanReport};
use crate::health::source_health;
use crate::store::Store;
use crate::upload::{Backoff, UploadError, Uploader};
use crate::{now_ms, Ctx};

const RECONCILE_EVERY: Duration = Duration::from_secs(30);
const HEARTBEAT_EVERY: Duration = Duration::from_secs(60);
/// The first update check waits for the collector to settle; later ones run daily.
const FIRST_UPDATE_CHECK: Duration = Duration::from_secs(5 * 60);
const UPDATE_EVERY: Duration = Duration::from_secs(24 * 3600);
const FLUSH_DELAY: Duration = Duration::from_secs(3);
/// An agent's completion hook fires as its last session lines land; wait a moment for them.
const HOOK_SETTLE: Duration = Duration::from_secs(1);
/// Hooks fire on every agent turn; reconciles requested by them are at least this far apart.
const HOOK_MIN_GAP: Duration = Duration::from_secs(5);
/// Editors and agents write in bursts; wait for a burst to settle before reading.
const EVENT_SETTLE: Duration = Duration::from_millis(300);
/// Acknowledged rows are kept this long so unchanged re-reads stay clean.
const KEEP_CLEAN_MS: i64 = 30 * 86_400_000;

pub fn scan_options(cfg: &Config) -> ScanOptions {
    ScanOptions {
        cutoff_ms: cfg.backfill_since_ms,
    }
}

/// Full scan of every enabled source.
pub fn scan_enabled(ctx: &Ctx, cfg: &Config, store: &mut Store) -> Result<ScanReport> {
    let env = cfg.env(&ctx.base_env);
    engine::scan_all(
        store,
        &ctx.enabled_adapters(cfg),
        &env,
        scan_options(cfg),
        &mut |_, _| {},
    )
}

pub fn uploader(ctx: &Ctx, cfg: &Config) -> Result<Option<Uploader>> {
    let creds = Credentials::load(&ctx.paths)?;
    Ok(creds.map(|c| Uploader::new(Api::new(ctx.http.clone(), &ctx.server(cfg)), c.device_token)))
}

/// `phtt run --once`: scan, upload everything queued with a heartbeat, exit.
pub async fn run_once(ctx: &Ctx) -> Result<()> {
    let cfg = Config::load_required(&ctx.paths)?;
    let mut store = Store::open(&ctx.paths.state_db())?;
    let report = scan_enabled(ctx, &cfg, &mut store)?;
    println!(
        "scanned: {} new records, {} changed",
        report.records(),
        report.changed_rows()
    );
    if cfg.paused {
        println!(
            "paused: {} records wait for `phtt resume`",
            store.pending()?
        );
        return Ok(());
    }
    let Some(mut up) = uploader(ctx, &cfg)? else {
        println!(
            "not paired: {} records queued; run `phtt setup` to start uploading",
            store.pending()?
        );
        return Ok(());
    };
    let sources = source_health(
        &cfg,
        &ctx.adapters(),
        &cfg.env(&ctx.base_env),
        &store,
        now_ms(),
    )?;
    let done = up
        .flush_with_retry(&mut store, Some(sources), &mut Backoff::standard(), 4)
        .await?;
    println!(
        "uploaded: {} records in {} requests",
        done.records, done.requests
    );
    store.prune_clean(now_ms() - KEEP_CLEAN_MS)?;
    Ok(())
}

/// What the loop is waiting for. Each deadline is independent; the loop wakes at the earliest.
struct Schedule {
    reconcile: Instant,
    last_reconcile: Option<Instant>,
    heartbeat: Instant,
    flush: Option<Instant>,
    settle: Option<Instant>,
    update: Instant,
}

impl Schedule {
    fn next_wake(&self) -> Instant {
        [
            Some(self.reconcile),
            Some(self.update),
            Some(self.heartbeat),
            self.flush,
            self.settle,
        ]
        .into_iter()
        .flatten()
        .min()
        .expect("reconcile is always scheduled")
    }

    /// Pulls the next reconcile forward for a hook request. Never pushes it back, so a burst of
    /// requests runs one reconcile, and the gap keeps back-to-back turns from rescanning
    /// continuously.
    fn reconcile_for_hook(&mut self, now: Instant) {
        let earliest = self.last_reconcile.map_or(now, |last| last + HOOK_MIN_GAP);
        self.reconcile = self.reconcile.min((now + HOOK_SETTLE).max(earliest));
    }

    fn flush_soon(&mut self, now: Instant) {
        let at = now + FLUSH_DELAY;
        self.flush = Some(self.flush.map_or(at, |f| f.min(at)));
    }
}

/// What the file watcher reports to the loop.
enum Wake {
    Source(PathBuf),
    Hook,
}

pub async fn run_forever(ctx: &Ctx) -> Result<()> {
    let mut cfg = Config::load_required(&ctx.paths)?;
    let mut store = Store::open(&ctx.paths.state_db())?;
    let mut up = uploader(ctx, &cfg)?;
    let mut backoff = Backoff::standard();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Wake>();
    let hook_dir = hook::prepare_dir(&ctx.paths).unwrap_or_else(|_| hook::dir(&ctx.paths));
    let watch_hook_dir = hook_dir.clone();
    let mut watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
        let Ok(event) = res else { return };
        if hook::is_request(&event, &watch_hook_dir) {
            let _ = tx.send(Wake::Hook);
            return;
        }
        for path in event.paths {
            if !path.starts_with(&watch_hook_dir) {
                let _ = tx.send(Wake::Source(path));
            }
        }
    })?;
    let mut hook_watched = false;
    let mut watched: BTreeSet<PathBuf> = BTreeSet::new();
    let mut changed: BTreeSet<PathBuf> = BTreeSet::new();
    let start = Instant::now();
    let mut due = Schedule {
        reconcile: start,
        last_reconcile: None,
        heartbeat: start,
        flush: Some(start),
        settle: None,
        update: start + FIRST_UPDATE_CHECK,
    };
    let mut shutdown = std::pin::pin!(shutdown_signal());
    tracing::info!(version = env!("CARGO_PKG_VERSION"), "collector started");

    loop {
        tokio::select! {
            Some(wake) = rx.recv() => {
                let now = Instant::now();
                let (mut sources, mut hook_requested) = (false, false);
                for wake in std::iter::once(wake).chain(std::iter::from_fn(|| rx.try_recv().ok())) {
                    match wake {
                        Wake::Source(path) => {
                            changed.insert(path);
                            sources = true;
                        }
                        Wake::Hook => hook_requested = true,
                    }
                }
                if sources {
                    due.settle.get_or_insert(now + EVENT_SETTLE);
                }
                if hook_requested {
                    due.reconcile_for_hook(now);
                }
                continue;
            }
            _ = tokio::time::sleep_until(due.next_wake()) => {}
            _ = &mut shutdown => break,
        }
        let now = Instant::now();

        if due.settle.is_some_and(|t| t <= now) {
            due.settle = None;
            let paths = std::mem::take(&mut changed);
            let env = cfg.env(&ctx.base_env);
            let report = tokio::task::block_in_place(|| {
                engine::scan_paths(
                    &mut store,
                    &ctx.enabled_adapters(&cfg),
                    &env,
                    &paths,
                    scan_options(&cfg),
                )
            });
            note_scan(report, &mut due, now);
        }

        if due.reconcile <= now {
            due.reconcile = now + RECONCILE_EVERY;
            due.last_reconcile = Some(now);
            rewatch_hook_dir(&mut watcher, &mut hook_watched, ctx, &hook_dir);
            match Config::load_required(&ctx.paths) {
                Ok(fresh) => cfg = fresh,
                Err(e) => tracing::warn!(error = %e, "keeping the previous config"),
            }
            up = uploader(ctx, &cfg)?;
            rewatch(&mut watcher, &mut watched, ctx, &cfg);
            let report = tokio::task::block_in_place(|| scan_enabled(ctx, &cfg, &mut store));
            note_scan(report, &mut due, now);
            store.prune_clean(now_ms() - KEEP_CLEAN_MS)?;
        }

        if due.update <= now {
            due.update = now + UPDATE_EVERY;
            if cfg.auto_update_on() {
                match crate::update::auto_update(ctx).await {
                    Ok(Some(version)) => {
                        tracing::info!(version, "installed an update");
                        match crate::update::restart_service(ctx) {
                            Ok(true) => {}
                            Ok(false) => tracing::info!(
                                "not running as a service; restart phtt to use the new version"
                            ),
                            Err(e) => {
                                tracing::warn!(error = %e, "could not restart after the update")
                            }
                        }
                    }
                    Ok(None) => {}
                    Err(e) => tracing::warn!(error = %e, "update check failed"),
                }
            }
        }

        let heartbeat = due.heartbeat <= now;
        let flush_due = due.flush.is_some_and(|t| t <= now);
        if !(heartbeat || flush_due) {
            continue;
        }
        if heartbeat {
            due.heartbeat = now + HEARTBEAT_EVERY;
        }
        due.flush = None;
        let Some(uploader) = up.as_mut().filter(|_| !cfg.paused) else {
            continue;
        };
        let sources = if heartbeat {
            Some(source_health(
                &cfg,
                &ctx.adapters(),
                &cfg.env(&ctx.base_env),
                &store,
                now_ms(),
            )?)
        } else {
            None
        };
        match uploader.flush(&mut store, sources, now_ms()).await {
            Ok(done) => {
                backoff.reset();
                if done.records > 0 {
                    tracing::info!(records = done.records, requests = done.requests, "uploaded");
                }
            }
            Err(UploadError::Revoked) => {
                tracing::error!(
                    "device revoked by the server; uploads stopped until `phtt setup` pairs again"
                );
                up = None;
            }
            Err(e) => {
                let delay = backoff.next_delay();
                tracing::warn!(error = %e, retry_in_s = delay.as_secs(), "upload failed");
                due.flush = Some(now + delay);
            }
        }
    }
    tracing::info!("collector stopped");
    Ok(())
}

fn note_scan(report: Result<ScanReport>, due: &mut Schedule, now: Instant) {
    match report {
        Ok(report) => {
            for (agent, scan) in &report.agents {
                if scan.records > 0 || scan.error.is_some() {
                    tracing::info!(
                        agent = agent.slug(),
                        records = scan.records,
                        error = scan.error.as_deref(),
                        "scanned"
                    );
                }
            }
            if report.changed_rows() > 0 {
                due.flush_soon(now);
            }
        }
        Err(e) => tracing::error!(error = %e, "scan failed"),
    }
}

/// Watches each existing root of the enabled sources; roots created later are picked up here.
fn rewatch(
    watcher: &mut notify::RecommendedWatcher,
    watched: &mut BTreeSet<PathBuf>,
    ctx: &Ctx,
    cfg: &Config,
) {
    let env = cfg.env(&ctx.base_env);
    let roots: BTreeSet<PathBuf> = ctx
        .enabled_adapters(cfg)
        .iter()
        .flat_map(|a| a.roots(&env))
        .collect();
    for gone in watched.difference(&roots).cloned().collect::<Vec<_>>() {
        let _ = watcher.unwatch(&gone);
        watched.remove(&gone);
    }
    for root in roots {
        if !watched.contains(&root) {
            match watcher.watch(&root, notify::RecursiveMode::Recursive) {
                Ok(()) => {
                    watched.insert(root);
                }
                Err(e) => {
                    tracing::warn!(kind = ?e.kind, "cannot watch a source directory; relying on periodic scans")
                }
            }
        }
    }
}

/// Watches the hook directory itself, not its children. It is recreated if someone deleted it.
fn rewatch_hook_dir(
    watcher: &mut notify::RecommendedWatcher,
    watched: &mut bool,
    ctx: &Ctx,
    dir: &std::path::Path,
) {
    if !dir.is_dir() {
        *watched = false;
        if hook::prepare_dir(&ctx.paths).is_err() {
            return;
        }
    }
    if !*watched {
        match watcher.watch(dir, notify::RecursiveMode::NonRecursive) {
            Ok(()) => *watched = true,
            Err(e) => {
                tracing::warn!(kind = ?e.kind, "cannot watch the hook directory; relying on periodic scans")
            }
        }
    }
}

async fn shutdown_signal() {
    #[cfg(unix)]
    {
        let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("installing a SIGTERM handler");
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = term.recv() => {}
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}
