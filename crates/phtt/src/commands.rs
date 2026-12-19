//! The smaller commands: status, preview, sources, pause, resume, doctor, uninstall.

use anyhow::{bail, Context, Result};
use phtt_core::consts::MAX_INGEST_BATCH;
use phtt_core::wire::{SourceHealth, SourceState};
use phtt_core::Agent;
use serde::Serialize;

use crate::api::{Api, CallError};
use crate::cli::SourcesAction;
use crate::config::{Config, Credentials};
use crate::health::source_health;
use crate::service::{self, Platform};
use crate::setup::Prompter;
use crate::store::Store;
use crate::ui;
use crate::upload::build_request;
use crate::{now_ms, Ctx, UsageError};

#[derive(Debug, Serialize)]
pub struct StatusReport {
    pub configured: bool,
    pub server: String,
    pub device_id: Option<String>,
    pub device_name: Option<String>,
    pub paired: bool,
    pub revoked: bool,
    pub paused: bool,
    pub pending_records: u64,
    pub last_upload_ms: Option<i64>,
    pub service: String,
    pub auto_update: bool,
    pub sources: Vec<SourceStatus>,
}

#[derive(Debug, Serialize)]
pub struct SourceStatus {
    pub agent: Agent,
    pub enabled: bool,
    pub state: SourceState,
    pub last_event_ms: Option<i64>,
    pub detail: Option<String>,
    pub files_tracked: u64,
    pub records_read: u64,
}

/// Opens the state database only if it exists, so read-only commands never create state.
fn open_existing_store(ctx: &Ctx) -> Result<Option<Store>> {
    let path = ctx.paths.state_db();
    if path.exists() {
        Ok(Some(Store::open(&path)?))
    } else {
        Ok(None)
    }
}

pub fn status_report(ctx: &Ctx) -> Result<StatusReport> {
    let cfg = Config::load(&ctx.paths)?;
    let configured = cfg.is_some();
    let cfg = cfg.unwrap_or_default();
    let store = open_existing_store(ctx)?;
    let creds = Credentials::load(&ctx.paths)?;
    let env = cfg.env(&ctx.base_env);
    let mut sources = Vec::new();
    if let Some(store) = &store {
        for health in source_health(&cfg, &ctx.adapters(), &env, store, now_ms())? {
            let stats = store.stats(health.agent)?;
            sources.push(SourceStatus {
                agent: health.agent,
                enabled: cfg.enabled(health.agent),
                state: health.state,
                last_event_ms: health.last_event_ms,
                detail: health.detail,
                files_tracked: store.tracked_files(health.agent)?,
                records_read: stats.records,
            });
        }
    }
    Ok(StatusReport {
        configured,
        server: ctx.server(&cfg),
        device_id: creds
            .as_ref()
            .and_then(|c| c.device_id.clone())
            .or(cfg.device_id.clone()),
        device_name: cfg.device_name.clone(),
        paired: creds.is_some(),
        revoked: store
            .as_ref()
            .map(Store::revoked)
            .transpose()?
            .unwrap_or(false),
        paused: cfg.paused,
        pending_records: store.as_ref().map(Store::pending).transpose()?.unwrap_or(0),
        last_upload_ms: store
            .as_ref()
            .map(Store::last_upload_ms)
            .transpose()?
            .flatten(),
        service: service_state(ctx).to_string(),
        auto_update: cfg.auto_update_on(),
        sources,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServiceState {
    NotInstalled,
    Running,
    Stopped,
    /// Registered, but the platform offers no cheap running check (Windows tasks).
    Registered,
}

impl std::fmt::Display for ServiceState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            ServiceState::NotInstalled => "not installed",
            ServiceState::Running => "running",
            ServiceState::Stopped => "installed, not running",
            ServiceState::Registered => "installed",
        })
    }
}

pub fn service_state(ctx: &Ctx) -> ServiceState {
    let spec = ctx.service_spec();
    let probe_ok = ctx
        .system
        .query(&service::state_probe(ctx.platform, &spec))
        .is_some();
    match ctx.platform {
        Platform::Windows if probe_ok => ServiceState::Registered,
        Platform::Windows => ServiceState::NotInstalled,
        _ if !spec.unit_file(ctx.platform).exists() => ServiceState::NotInstalled,
        _ if probe_ok => ServiceState::Running,
        _ => ServiceState::Stopped,
    }
}

pub fn status(ctx: &Ctx, json: bool) -> Result<()> {
    let report = status_report(ctx)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(());
    }
    if !report.configured {
        println!("phtt is not set up. Run `phtt setup`.");
        return Ok(());
    }
    let pairing = match (report.paired, report.revoked) {
        (false, _) => "not paired (run `phtt setup`)".to_string(),
        (true, true) => {
            "REVOKED by the server; uploads stopped (run `phtt setup` to pair again)".to_string()
        }
        (true, false) => format!(
            "paired{}",
            report
                .device_id
                .as_deref()
                .map(|d| format!(" as {d}"))
                .unwrap_or_default()
        ),
    };
    let pairing = if !report.paired || report.revoked {
        ui::red(&pairing)
    } else {
        ui::green(&pairing)
    };
    let uploads = if report.paused {
        ui::yellow("paused (`phtt resume` to continue)")
    } else {
        ui::green("on")
    };
    let row = |label: &str, value: String| println!("{} {value}", ui::dim(&format!("{label:<13}")));
    println!(
        "{}",
        ui::bold(&format!("phtt {}", env!("CARGO_PKG_VERSION")))
    );
    row("server", report.server.clone());
    row(
        "device",
        report.device_name.as_deref().unwrap_or("-").to_string(),
    );
    row("pairing", pairing);
    row("uploads", uploads);
    row("queued", format!("{} records", report.pending_records));
    row(
        "last upload",
        report.last_upload_ms.map_or("never".into(), ago),
    );
    row("service", report.service.clone());
    row(
        "updates",
        if report.auto_update {
            "automatic (`phtt update --check` to look now)".to_string()
        } else {
            "manual (`phtt update`)".to_string()
        },
    );
    println!("{}", ui::bold("sources"));
    for s in &report.sources {
        let state = serde_json::to_value(s.state)?
            .as_str()
            .unwrap_or_default()
            .to_string();
        let last = s.last_event_ms.map_or("no usage yet".into(), |ms| {
            format!("last usage {}", ago(ms))
        });
        println!(
            "  {:<12} {:<9} {:<11} {} files, {} records, {last}{}",
            s.agent.slug(),
            if s.enabled { "enabled" } else { "disabled" },
            state,
            s.files_tracked,
            s.records_read,
            s.detail
                .as_deref()
                .map(|d| format!(" ({d})"))
                .unwrap_or_default()
        );
    }
    Ok(())
}

fn ago(ms: i64) -> String {
    let secs = (now_ms() - ms).max(0) / 1000;
    match secs {
        0..=59 => format!("{secs}s ago"),
        60..=3599 => format!("{}m ago", secs / 60),
        3600..=86_399 => format!("{}h ago", secs / 3600),
        _ => format!("{}d ago", secs / 86_400),
    }
}

/// The exact JSON body of the next `/api/ingest` call, built by the uploader's own function.
pub fn preview_body(ctx: &Ctx, n: usize) -> Result<String> {
    let cfg = Config::load_required(&ctx.paths)?;
    let Some(store) = open_existing_store(ctx)? else {
        bail!("nothing has been read yet; run `phtt setup` or `phtt run --once`")
    };
    let rows = store.dirty_batch(n.min(MAX_INGEST_BATCH))?;
    let sources = source_health(
        &cfg,
        &ctx.adapters(),
        &cfg.env(&ctx.base_env),
        &store,
        now_ms(),
    )?;
    let body = build_request(&rows, sources)?;
    Ok(serde_json::to_string_pretty(&body)?)
}

pub fn preview(ctx: &Ctx, n: usize) -> Result<()> {
    println!("{}", preview_body(ctx, n)?);
    Ok(())
}

pub fn sources(ctx: &Ctx, action: Option<SourcesAction>) -> Result<()> {
    let mut cfg = Config::load_required(&ctx.paths)?;
    match action.unwrap_or(SourcesAction::List) {
        SourcesAction::List => list_sources(ctx, &cfg),
        SourcesAction::Enable { agent } => {
            if !cfg.sources.contains(&agent) {
                cfg.sources.push(agent);
                cfg.sources.sort();
            }
            cfg.save(&ctx.paths)?;
            println!(
                "{} enabled. The service picks this up within 30 seconds.",
                agent.display_name()
            );
            Ok(())
        }
        SourcesAction::Disable { agent } => {
            cfg.sources.retain(|a| *a != agent);
            cfg.save(&ctx.paths)?;
            println!(
                "{} disabled. Nothing more is read from it.",
                agent.display_name()
            );
            Ok(())
        }
        SourcesAction::Add { agent, path } => {
            let path = std::fs::canonicalize(&path)
                .with_context(|| format!("{} does not exist", path.display()))?;
            if !path.is_dir() {
                return Err(UsageError(format!("{} is not a directory", path.display())).into());
            }
            let roots = cfg.extra_roots.entry(agent).or_default();
            if !roots.contains(&path) {
                roots.push(path.clone());
            }
            if !cfg.sources.contains(&agent) {
                cfg.sources.push(agent);
                cfg.sources.sort();
            }
            cfg.save(&ctx.paths)?;
            println!(
                "{} sessions will also be read from {}.",
                agent.display_name(),
                path.display()
            );
            Ok(())
        }
        SourcesAction::Rescan => {
            let mut store = Store::open(&ctx.paths.state_db())?;
            let report = crate::daemon::scan_enabled(ctx, &cfg, &mut store)?;
            for (agent, scan) in &report.agents {
                println!(
                    "  {:<12} {} files, {} new records{}",
                    agent.slug(),
                    scan.files,
                    scan.records,
                    scan.error
                        .as_deref()
                        .map(|e| format!(" ({e})"))
                        .unwrap_or_default()
                );
            }
            println!("{} records queued for upload.", store.pending()?);
            Ok(())
        }
    }
}

fn list_sources(ctx: &Ctx, cfg: &Config) -> Result<()> {
    let discoveries = (ctx.discover)(&cfg.env(&ctx.base_env));
    for d in discoveries {
        println!(
            "{:<12} {:<9} {}",
            d.agent.slug(),
            if cfg.enabled(d.agent) {
                "enabled"
            } else {
                "disabled"
            },
            if d.found() {
                format!("{} session files", d.session_files)
            } else {
                "not found".into()
            }
        );
        for root in &d.roots {
            println!("  {}", root.display());
        }
        if !d.hosts.is_empty() {
            println!("  hosts: {}", d.hosts.join(", "));
        }
    }
    Ok(())
}

pub async fn set_paused(ctx: &Ctx, paused: bool) -> Result<()> {
    let mut cfg = Config::load_required(&ctx.paths)?;
    cfg.paused = paused;
    cfg.save(&ctx.paths)?;
    if !paused {
        println!("Uploads resumed. Usage recorded while paused is sent now.");
        return Ok(());
    }
    println!(
        "Uploads paused. Usage is still recorded locally and is sent when you run `phtt resume`."
    );
    // Best effort, so the dashboard shows the pause instead of a silent device.
    if let (Some(creds), Some(store)) = (Credentials::load(&ctx.paths)?, open_existing_store(ctx)?)
    {
        let sources: Vec<SourceHealth> = source_health(
            &cfg,
            &ctx.adapters(),
            &cfg.env(&ctx.base_env),
            &store,
            now_ms(),
        )?;
        let api = Api::new(ctx.http.clone(), &ctx.server(&cfg));
        let body = phtt_core::wire::IngestRequest {
            records: Vec::new(),
            sources,
        };
        let _ = api.ingest(&creds.device_token, &body).await;
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Verdict {
    Ok,
    Warn,
    Fail,
}

struct Doctor {
    failed: bool,
}

impl Doctor {
    fn report(&mut self, verdict: Verdict, check: &str, detail: impl std::fmt::Display) {
        let tag = match verdict {
            Verdict::Ok => ui::green("ok  "),
            Verdict::Warn => ui::yellow("warn"),
            Verdict::Fail => ui::red("FAIL"),
        };
        self.failed |= verdict == Verdict::Fail;
        println!("[{tag}] {check:<14} {detail}");
    }
}

pub async fn doctor(ctx: &Ctx) -> Result<()> {
    let mut doc = Doctor { failed: false };
    doc.report(Verdict::Ok, "version", env!("CARGO_PKG_VERSION"));
    doc.report(Verdict::Ok, "config dir", ctx.paths.config_dir.display());
    doc.report(Verdict::Ok, "state dir", ctx.paths.state_dir.display());
    for dir in [&ctx.paths.config_dir, &ctx.paths.state_dir] {
        if dir.exists() && !writable(dir) {
            doc.report(
                Verdict::Fail,
                "permissions",
                format!("{} is not writable", dir.display()),
            );
        }
    }

    let cfg = match Config::load(&ctx.paths) {
        Ok(Some(cfg)) => {
            doc.report(Verdict::Ok, "config", "loaded");
            cfg
        }
        Ok(None) => {
            doc.report(Verdict::Fail, "config", "missing; run `phtt setup`");
            Config::default()
        }
        Err(e) => {
            doc.report(Verdict::Fail, "config", format!("{e:#}"));
            Config::default()
        }
    };
    if cfg.paused {
        doc.report(
            Verdict::Warn,
            "uploads",
            "paused; `phtt resume` to continue",
        );
    }

    let env = cfg.env(&ctx.base_env);
    for adapter in ctx.enabled_adapters(&cfg) {
        let roots = adapter.roots(&env);
        let (verdict, detail) = if roots.is_empty() {
            (
                Verdict::Warn,
                "enabled but no session directory found".to_string(),
            )
        } else {
            (
                Verdict::Ok,
                format!(
                    "{} director{}",
                    roots.len(),
                    if roots.len() == 1 { "y" } else { "ies" }
                ),
            )
        };
        doc.report(
            verdict,
            &format!("source {}", adapter.agent().slug()),
            detail,
        );
    }

    let creds = match Credentials::load(&ctx.paths) {
        Ok(c) => c,
        Err(e) => {
            doc.report(Verdict::Fail, "credentials", format!("{e:#}"));
            None
        }
    };
    match &creds {
        None => doc.report(Verdict::Fail, "credentials", "not paired; run `phtt setup`"),
        Some(_) => doc.report(Verdict::Ok, "credentials", credentials_permissions(ctx)),
    }

    let server = ctx.server(&cfg);
    let api = Api::new(ctx.http.clone(), &server);
    match api.healthz().await {
        Ok(date) => {
            doc.report(Verdict::Ok, "server", format!("{server} reachable"));
            match date.map(|d| clock_skew_secs(d, std::time::SystemTime::now())) {
                Some(skew) if skew.abs() > 300 => doc.report(
                    Verdict::Warn,
                    "clock",
                    format!("{skew}s off the server clock; usage times may look wrong"),
                ),
                Some(skew) => doc.report(
                    Verdict::Ok,
                    "clock",
                    format!("{skew}s off the server clock"),
                ),
                None => doc.report(Verdict::Warn, "clock", "server sent no Date header"),
            }
        }
        Err(e) => doc.report(Verdict::Fail, "server", format!("{server}: {e}")),
    }

    let store = open_existing_store(ctx)?;
    if store
        .as_ref()
        .map(Store::revoked)
        .transpose()?
        .unwrap_or(false)
    {
        doc.report(
            Verdict::Fail,
            "device",
            "revoked by the server; run `phtt setup` to pair again",
        );
    }
    if let Some(creds) = &creds {
        match api.ping(&creds.device_token).await {
            Ok(()) => doc.report(Verdict::Ok, "token", "accepted by the server"),
            Err(CallError::Unauthorized) => {
                if let Some(store) = &store {
                    store.set_revoked(true)?;
                }
                doc.report(
                    Verdict::Fail,
                    "token",
                    "rejected; the device was revoked. Run `phtt setup`",
                )
            }
            Err(e) => doc.report(Verdict::Warn, "token", format!("not checked: {e}")),
        }
    }
    if let Some(store) = &store {
        let pending = store.pending()?;
        let last = store.last_upload_ms()?.map_or("never".to_string(), ago);
        doc.report(
            Verdict::Ok,
            "queue",
            format!("{pending} records waiting, last upload {last}"),
        );
    }

    let service = service_state(ctx);
    let verdict = match service {
        ServiceState::Running | ServiceState::Registered => Verdict::Ok,
        ServiceState::NotInstalled | ServiceState::Stopped => Verdict::Warn,
    };
    doc.report(verdict, "service", service);

    if doc.failed {
        bail!("some checks failed");
    }
    Ok(())
}

pub fn clock_skew_secs(server: std::time::SystemTime, local: std::time::SystemTime) -> i64 {
    match local.duration_since(server) {
        Ok(d) => d.as_secs() as i64,
        Err(e) => -(e.duration().as_secs() as i64),
    }
}

fn writable(dir: &std::path::Path) -> bool {
    let probe = dir.join(".phtt-write-test");
    let ok = std::fs::write(&probe, b"").is_ok();
    let _ = std::fs::remove_file(&probe);
    ok
}

fn credentials_permissions(ctx: &Ctx) -> String {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        match std::fs::metadata(ctx.paths.credentials_file()) {
            Ok(m) if m.permissions().mode() & 0o077 == 0 => "present, private (0600)".into(),
            Ok(m) => format!(
                "present, but readable by others ({:o}); run `chmod 600`",
                m.permissions().mode() & 0o777
            ),
            Err(e) => format!("unreadable ({})", e.kind()),
        }
    }
    #[cfg(not(unix))]
    {
        let _ = ctx;
        "present (protected by the user profile's ACL)".into()
    }
}

pub async fn uninstall(ctx: &Ctx, purge: bool, yes: bool) -> Result<()> {
    if !yes {
        if !ctx.interactive {
            return Err(
                UsageError("uninstall needs --yes when not run from a terminal".into()).into(),
            );
        }
        let what = if purge {
            "remove the service, revoke this device, and delete all phtt data"
        } else {
            "remove the service and revoke this device"
        };
        if !Prompter::new(true).confirm(&format!("This will {what}. Continue?")) {
            println!("Nothing changed.");
            return Ok(());
        }
    }
    let spec = ctx.service_spec();
    let had_service = service_state(ctx) != ServiceState::NotInstalled;
    service::execute(
        ctx.system.as_ref(),
        &service::uninstall_plan(ctx.platform, &spec),
    )?;
    if had_service {
        println!("Service removed.");
    }

    let cfg = Config::load(&ctx.paths)?.unwrap_or_default();
    if let Some(creds) = Credentials::load(&ctx.paths)? {
        let api = Api::new(ctx.http.clone(), &ctx.server(&cfg));
        match api.revoke(&creds.device_token).await {
            Ok(()) => println!("Device revoked on {}.", api.server()),
            Err(CallError::Unauthorized) => println!("Device was already revoked."),
            Err(e) => println!(
                "Could not revoke the device ({e}); remove it from the dashboard's device list."
            ),
        }
    }
    let api_url = format!("{}/api/coding", ctx.server(&cfg).trim_end_matches('/'));
    if crate::wakatime::remove(&crate::wakatime::config_path(ctx), &api_url)? {
        println!("Editor settings removed from the WakaTime config.");
    }
    if Credentials::delete(&ctx.paths)? {
        println!("Credentials deleted.");
    }
    if purge {
        let state = ctx.paths.state_db();
        for file in [
            state.clone(),
            state.with_extension("db-wal"),
            state.with_extension("db-shm"),
            ctx.paths.config_file(),
        ] {
            remove_if_present(&file)?;
        }
        match std::fs::remove_dir_all(ctx.paths.log_dir()) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
        for dir in [&ctx.paths.state_dir, &ctx.paths.config_dir] {
            let _ = std::fs::remove_dir(dir);
        }
        println!("State and config deleted.");
    }
    println!("Agent histories were not touched.");
    Ok(())
}

fn remove_if_present(path: &std::path::Path) -> Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}
