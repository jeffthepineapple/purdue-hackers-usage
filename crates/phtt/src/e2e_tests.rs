//! Whole-command tests against a local fake of ID, the phtt server, and GitHub releases.

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use phtt_core::wire::IngestRequest;
use phtt_core::{Adapter, Agent, Env};
use serde_json::{json, Value};

use crate::cli::{Backfill, SetupArgs};
use crate::config::{Config, Credentials};
use crate::engine::tests::{line, FakeAdapter};
use crate::paths::Paths;
use crate::service::{Platform, System};
use crate::store::Store;
use crate::upload::{Backoff, UploadError, Uploader};
use crate::{api, commands, daemon, setup, update, Ctx};

#[derive(Default)]
struct FakeState {
    /// Scripted `/oauth2/token` answers; empty means approve.
    token_answers: VecDeque<(u16, Value)>,
    /// Scripted `/api/ingest` statuses served before normal handling.
    ingest_failures: VecDeque<u16>,
    max_batch: Option<usize>,
    tokens: HashSet<String>,
    accepted: Vec<IngestRequest>,
    hits: HashMap<String, usize>,
    token_forms: Vec<String>,
    files: HashMap<String, Vec<u8>>,
    release_json: Option<Value>,
}

struct FakeServer {
    url: String,
    state: Arc<Mutex<FakeState>>,
    server: Arc<tiny_http::Server>,
}

impl Drop for FakeServer {
    fn drop(&mut self) {
        self.server.unblock();
    }
}

impl FakeServer {
    fn start() -> FakeServer {
        let server = Arc::new(tiny_http::Server::http("127.0.0.1:0").unwrap());
        let url = format!("http://{}", server.server_addr().to_ip().unwrap());
        let state = Arc::new(Mutex::new(FakeState::default()));
        let (srv, st, base) = (server.clone(), state.clone(), url.clone());
        std::thread::spawn(move || {
            for mut req in srv.incoming_requests() {
                let mut body = String::new();
                let _ = req.as_reader().read_to_string(&mut body);
                let auth = req
                    .headers()
                    .iter()
                    .find(|h| h.field.equiv("Authorization"))
                    .map(|h| h.value.as_str().trim_start_matches("Bearer ").to_string());
                let path = req.url().to_string();
                let (status, bytes) = handle(
                    &mut st.lock().unwrap(),
                    &base,
                    req.method().as_str(),
                    &path,
                    auth,
                    &body,
                );
                let _ = req.respond(tiny_http::Response::from_data(bytes).with_status_code(status));
            }
        });
        FakeServer { url, state, server }
    }

    fn hits(&self, key: &str) -> usize {
        self.state
            .lock()
            .unwrap()
            .hits
            .get(key)
            .copied()
            .unwrap_or(0)
    }

    fn accepted_event_ids(&self) -> Vec<String> {
        let st = self.state.lock().unwrap();
        st.accepted
            .iter()
            .flat_map(|r| r.records.iter().map(|r| r.event_id.clone()))
            .collect()
    }
}

fn handle(
    st: &mut FakeState,
    base: &str,
    method: &str,
    path: &str,
    auth: Option<String>,
    body: &str,
) -> (u16, Vec<u8>) {
    *st.hits.entry(format!("{method} {path}")).or_default() += 1;
    let authed = auth.is_some_and(|t| st.tokens.contains(&t));
    let json = |v: Value| v.to_string().into_bytes();
    match (method, path) {
        ("POST", "/device/code") => (
            200,
            json(json!({
                "device_code": "dc-1", "user_code": "ABCD-EFGH",
                "verification_uri": format!("{base}/device"),
                "verification_uri_complete": format!("{base}/device?user_code=ABCD-EFGH"),
                "expires_in": 600, "interval": 1
            })),
        ),
        ("POST", "/oauth2/token") => {
            st.token_forms.push(body.to_string());
            match st.token_answers.pop_front() {
                Some((status, v)) => (status, json(v)),
                None => (
                    200,
                    json(
                        json!({ "id_token": "id-token-ok", "access_token": "a", "token_type": "Bearer" }),
                    ),
                ),
            }
        }
        ("POST", "/api/pair") => {
            let req: Value = serde_json::from_str(body).unwrap_or_default();
            if req["id_token"] != "id-token-ok" {
                return (401, json(json!({ "error": "bad id token" })));
            }
            st.tokens.insert("phtt_dt_fake".into());
            (
                200,
                json(
                    json!({ "device_id": "dev_1", "device_token": "phtt_dt_fake", "user": { "id": "u1", "name": "Ada" } }),
                ),
            )
        }
        ("POST", "/api/ingest") => {
            if !authed {
                return (401, json(json!({ "error": "revoked" })));
            }
            if let Some(status) = st.ingest_failures.pop_front() {
                return (status, json(json!({ "error": "scripted" })));
            }
            let req: IngestRequest = serde_json::from_str(body).unwrap();
            if st.max_batch.is_some_and(|m| req.records.len() > m) || req.records.len() > 500 {
                return (413, json(json!({ "error": "too many records" })));
            }
            let n = req.records.len();
            st.accepted.push(req);
            (200, json(json!({ "accepted": n })))
        }
        ("GET", "/api/ping") if authed => (200, json(json!({ "ok": true }))),
        ("GET", "/api/ping") => (401, json(json!({ "error": "revoked" }))),
        ("DELETE", "/api/device") if authed => {
            st.tokens.clear();
            (204, Vec::new())
        }
        ("GET", "/healthz") => (200, json(json!({ "ok": true }))),
        ("GET", p) if p.starts_with("/repos/") => match &st.release_json {
            Some(v) => (200, json(v.clone())),
            None => (404, json(json!({ "message": "Not Found" }))),
        },
        ("GET", p) if p.starts_with("/dl/") => match st.files.get(&p[4..]) {
            Some(bytes) => (200, bytes.clone()),
            None => (404, Vec::new()),
        },
        _ => (404, json(json!({ "error": "not found" }))),
    }
}

/// Records service-manager commands and writes files for real (all inside temp dirs).
#[derive(Default, Clone)]
struct RecordingSystem {
    commands: Arc<Mutex<Vec<String>>>,
}

impl System for RecordingSystem {
    fn write(&self, path: &Path, contents: &[u8]) -> anyhow::Result<()> {
        crate::paths::write_atomic(path, contents, false)
    }

    fn remove(&self, path: &Path) -> anyhow::Result<()> {
        let _ = std::fs::remove_file(path);
        Ok(())
    }

    fn run(&self, argv: &[String]) -> anyhow::Result<String> {
        self.commands.lock().unwrap().push(argv.join(" "));
        Ok(String::new())
    }

    fn query(&self, _argv: &[String]) -> Option<String> {
        Some(String::new())
    }

    fn open_url(&self, url: &str) {
        self.commands.lock().unwrap().push(format!("open {url}"));
    }
}

struct World {
    dir: tempfile::TempDir,
    server: FakeServer,
    system: RecordingSystem,
}

impl World {
    fn new() -> World {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("home/sessions/proj")).unwrap();
        World {
            dir,
            server: FakeServer::start(),
            system: RecordingSystem::default(),
        }
    }

    fn home(&self) -> PathBuf {
        self.dir.path().join("home")
    }

    fn sessions(&self) -> PathBuf {
        self.home().join("sessions")
    }

    fn ctx(&self) -> Ctx {
        let root = self.sessions();
        let adapter = move || FakeAdapter {
            agent: Agent::Codex,
            root: root.clone(),
        };
        let discover_adapter = adapter();
        Ctx {
            paths: Paths::under(&self.dir.path().join("phtt")),
            base_env: Env {
                home: self.home(),
                ..Env::default()
            },
            adapters: vec![Box::new(adapter())],
            discover: Box::new(move |env: &Env| vec![discover_adapter.discover(env)]),
            server_override: Some(self.server.url.clone()),
            id_base: self.server.url.clone(),
            release_api: self.server.url.clone(),
            system: Box::new(self.system.clone()),
            interactive: false,
            exe: self.dir.path().join("bin/phtt"),
            platform: Platform::Linux,
            http: api::http_client(),
            id_second: Duration::from_millis(1),
            uid: "1000".into(),
            windows_user: String::new(),
        }
    }

    fn write_session(&self, name: &str, lines: &[String]) {
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.sessions().join("proj").join(name))
            .unwrap();
        for l in lines {
            f.write_all(l.as_bytes()).unwrap();
        }
    }

    fn store(&self) -> Store {
        Store::open(&self.ctx().paths.state_db()).unwrap()
    }
}

fn recent(i: i64) -> i64 {
    crate::now_ms() - 60_000 + i
}

fn yes_args() -> SetupArgs {
    SetupArgs {
        yes: true,
        backfill: Some(Backfill::All),
        ..SetupArgs::default()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn setup_yes_pairs_imports_installs_verifies_and_is_idempotent() {
    let w = World::new();
    w.write_session(
        "a.jsonl",
        &[
            line("e1", recent(1), 10),
            line("e2", recent(2), 20),
            line("e3", recent(3), 30),
        ],
    );
    w.server.state.lock().unwrap().token_answers = VecDeque::from([
        (400, json!({ "error": "authorization_pending" })),
        (400, json!({ "error": "slow_down" })),
    ]);
    let ctx = w.ctx();

    setup::setup(&ctx, &yes_args()).await.unwrap();

    let creds = Credentials::load(&ctx.paths).unwrap().unwrap();
    assert_eq!(creds.device_token, "phtt_dt_fake");
    let cfg = Config::load(&ctx.paths).unwrap().unwrap();
    assert_eq!(cfg.device_id.as_deref(), Some("dev_1"));
    assert_eq!(
        cfg.sources,
        vec![Agent::Codex],
        "defaults to the found agents"
    );
    assert_eq!(
        w.server.hits("POST /oauth2/token"),
        3,
        "pending and slow_down keep polling"
    );
    let form = w.server.state.lock().unwrap().token_forms[0].clone();
    assert!(form.contains("grant_type=urn%3Aietf%3Aparams%3Aoauth%3Agrant-type%3Adevice_code"));
    assert!(form.contains("device_code=dc-1"));

    let unit = w.home().join(".config/systemd/user/phtt.service");
    let unit_text = std::fs::read_to_string(&unit).unwrap();
    assert!(unit_text.contains(&format!(
        "--config-dir {} run",
        ctx.paths.config_dir.display()
    )));
    assert!(w
        .system
        .commands
        .lock()
        .unwrap()
        .iter()
        .any(|c| c == "systemctl --user restart phtt.service"));

    {
        let st = w.server.state.lock().unwrap();
        assert_eq!(st.accepted.len(), 1, "setup verifies with one heartbeat");
        assert!(st.accepted[0].records.is_empty());
        assert_eq!(st.accepted[0].sources[0].agent, Agent::Codex);
    }
    assert_eq!(w.store().pending().unwrap(), 3);
    let cfg = std::fs::read_to_string(w.home().join(".wakatime.cfg")).unwrap();
    assert!(cfg.contains("/api/coding") && cfg.contains("api_key = phtt_dt_fake"));

    setup::setup(&ctx, &yes_args()).await.unwrap();
    assert_eq!(
        w.server.hits("POST /device/code"),
        1,
        "a valid pairing is kept"
    );
    assert_eq!(w.server.hits("POST /api/pair"), 1);
    assert_eq!(
        w.store().pending().unwrap(),
        3,
        "history is not imported twice"
    );

    daemon::run_once(&ctx).await.unwrap();
    let mut ids = w.server.accepted_event_ids();
    assert_eq!(ids.len(), 3);
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), 3);
    assert_eq!(w.store().pending().unwrap(), 0);

    w.write_session("a.jsonl", &[line("e4", recent(4), 40)]);
    daemon::run_once(&ctx).await.unwrap();
    assert_eq!(
        w.server.accepted_event_ids().len(),
        4,
        "only the new record is sent"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn setup_dry_run_changes_nothing() {
    let w = World::new();
    w.write_session("a.jsonl", &[line("e1", recent(1), 10)]);
    let ctx = w.ctx();
    let mut args = yes_args();
    args.dry_run = true;
    let ctx = Ctx {
        system: Box::new(crate::service::DryRunSystem),
        ..ctx
    };
    setup::setup(&ctx, &args).await.unwrap();
    assert!(!ctx.paths.config_dir.exists());
    assert!(!w.home().join(".config/systemd").exists());
    let hits: usize = w.server.state.lock().unwrap().hits.values().sum();
    assert_eq!(hits, 0, "a dry run does not contact ID or the server");
}

#[tokio::test(flavor = "multi_thread")]
async fn pairing_stops_on_denied_and_expired() {
    let w = World::new();
    let ctx = w.ctx();
    for (error, expect) in [("access_denied", "denied"), ("expired_token", "expired")] {
        w.server.state.lock().unwrap().token_answers =
            VecDeque::from([(400, json!({ "error": error }))]);
        let err = setup::setup(
            &ctx,
            &SetupArgs {
                no_service: true,
                ..yes_args()
            },
        )
        .await
        .unwrap_err();
        assert!(err.to_string().contains(expect), "{err}");
        assert!(Credentials::load(&ctx.paths).unwrap().is_none());
    }
}

fn paired_ctx(w: &World, token: &str) -> Ctx {
    let ctx = w.ctx();
    Config {
        sources: vec![Agent::Codex],
        ..Config::default()
    }
    .save(&ctx.paths)
    .unwrap();
    Credentials {
        device_id: Some("dev_1".into()),
        device_token: token.into(),
    }
    .save(&ctx.paths)
    .unwrap();
    ctx
}

#[tokio::test(flavor = "multi_thread")]
async fn ingest_401_marks_the_device_revoked_and_stops_uploading() {
    let w = World::new();
    w.write_session("a.jsonl", &[line("e1", recent(1), 10)]);
    let ctx = paired_ctx(&w, "phtt_dt_revoked");

    let err = daemon::run_once(&ctx).await.unwrap_err();
    assert!(err
        .downcast_ref::<UploadError>()
        .is_some_and(|e| matches!(e, UploadError::Revoked)));
    let report = commands::status_report(&ctx).unwrap();
    assert!(report.revoked);
    assert_eq!(report.pending_records, 1, "nothing is lost");

    let before = w.server.hits("POST /api/ingest");
    assert!(daemon::run_once(&ctx).await.is_err());
    assert_eq!(
        w.server.hits("POST /api/ingest"),
        before,
        "a revoked device does not call the server"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn ingest_413_halves_the_batch_until_it_fits() {
    let w = World::new();
    w.server.state.lock().unwrap().tokens.insert("t".into());
    w.server.state.lock().unwrap().max_batch = Some(3);
    let lines: Vec<String> = (0..7)
        .map(|i| line(&format!("e{i}"), recent(i), 1))
        .collect();
    w.write_session("a.jsonl", &lines);
    let ctx = paired_ctx(&w, "t");
    let cfg = Config::load_required(&ctx.paths).unwrap();
    let mut store = w.store();
    daemon::scan_enabled(&ctx, &cfg, &mut store).unwrap();

    let mut up = Uploader::new(api::Api::new(ctx.http.clone(), &w.server.url), "t".into());
    let done = up.flush(&mut store, None, 1).await.unwrap();
    assert_eq!(done.records, 7);
    assert!(up.batch_limit() <= 3);
    assert_eq!(store.pending().unwrap(), 0);
    let st = w.server.state.lock().unwrap();
    assert!(st.accepted.iter().all(|r| r.records.len() <= 3));
    let mut ts: Vec<i64> = st
        .accepted
        .iter()
        .flat_map(|r| r.records.iter().map(|r| r.ts_ms))
        .collect();
    let sorted = {
        let mut s = ts.clone();
        s.sort();
        s
    };
    assert_eq!(ts, sorted, "oldest first");
    ts.dedup();
    assert_eq!(ts.len(), 7);
}

#[tokio::test(flavor = "multi_thread")]
async fn transient_failures_are_retried_with_backoff() {
    let w = World::new();
    w.server.state.lock().unwrap().tokens.insert("t".into());
    w.write_session("a.jsonl", &[line("e1", recent(1), 10)]);
    let ctx = paired_ctx(&w, "t");
    let cfg = Config::load_required(&ctx.paths).unwrap();
    let mut store = w.store();
    daemon::scan_enabled(&ctx, &cfg, &mut store).unwrap();
    let mut up = Uploader::new(api::Api::new(ctx.http.clone(), &w.server.url), "t".into());
    let mut backoff = Backoff::new(Duration::from_millis(1), Duration::from_millis(4));

    w.server.state.lock().unwrap().ingest_failures = VecDeque::from([503, 502, 503]);
    let err = up
        .flush_with_retry(&mut store, None, &mut backoff, 3)
        .await
        .unwrap_err();
    assert!(matches!(err, UploadError::Transient(_)));
    assert_eq!(store.pending().unwrap(), 1, "a failed batch stays queued");

    w.server.state.lock().unwrap().ingest_failures = VecDeque::from([500]);
    up.flush_with_retry(&mut store, None, &mut backoff, 3)
        .await
        .unwrap();
    assert_eq!(store.pending().unwrap(), 0);
    assert_eq!(w.server.hits("POST /api/ingest"), 5);
}

#[tokio::test(flavor = "multi_thread")]
async fn preview_holds_only_usage_fields_and_no_paths() {
    let w = World::new();
    w.write_session(
        "secret-project.jsonl",
        &[line("e1", recent(1), 10), line("e2", recent(2), 20)],
    );
    let ctx = paired_ctx(&w, "t");
    let cfg = Config::load_required(&ctx.paths).unwrap();
    daemon::scan_enabled(&ctx, &cfg, &mut w.store()).unwrap();

    let body = commands::preview_body(&ctx, 10).unwrap();
    assert!(!body.contains("secret-project") && !body.contains(&*w.home().to_string_lossy()));
    let v: Value = serde_json::from_str(&body).unwrap();
    let allowed: HashSet<&str> = [
        "event_id",
        "ts_ms",
        "agent",
        "host",
        "provider",
        "model",
        "input",
        "output",
        "cache_read",
        "cache_write",
        "reasoning",
    ]
    .into();
    let records = v["records"].as_array().unwrap();
    assert_eq!(records.len(), 2);
    for r in records {
        for key in r.as_object().unwrap().keys() {
            assert!(allowed.contains(key.as_str()), "unexpected field {key}");
        }
    }
    let top: Vec<&String> = v.as_object().unwrap().keys().collect();
    assert_eq!(top, ["records", "sources"]);
    assert_eq!(
        w.server.hits("POST /api/ingest"),
        0,
        "preview sends nothing"
    );
}

fn tar_xz(dir: &str, binary: &[u8]) -> Vec<u8> {
    let mut builder = tar::Builder::new(Vec::new());
    let mut header = tar::Header::new_gnu();
    header.set_size(binary.len() as u64);
    header.set_mode(0o755);
    header.set_cksum();
    builder
        .append_data(&mut header, format!("{dir}/phtt"), binary)
        .unwrap();
    let tar = builder.into_inner().unwrap();
    let mut out = Vec::new();
    lzma_rs::xz_compress(&mut std::io::Cursor::new(tar), &mut out).unwrap();
    out
}

#[cfg(all(unix, target_arch = "x86_64", target_os = "linux", target_env = "gnu"))]
#[tokio::test(flavor = "multi_thread")]
async fn update_verifies_and_swaps_the_binary_then_restarts_the_service() {
    use sha2::Digest;
    let w = World::new();
    let ctx = w.ctx();
    std::fs::create_dir_all(ctx.exe.parent().unwrap()).unwrap();
    std::fs::write(&ctx.exe, b"old binary").unwrap();
    let unit = ctx.service_spec().unit_file(Platform::Linux);
    std::fs::create_dir_all(unit.parent().unwrap()).unwrap();
    std::fs::write(&unit, "unit").unwrap();

    let archive = update::archive_name("x86_64-unknown-linux-gnu");
    let bytes = tar_xz("phtt-x86_64-unknown-linux-gnu", b"new binary");
    let sum = hex::encode(sha2::Sha256::digest(&bytes));
    {
        let mut st = w.server.state.lock().unwrap();
        st.files.insert(archive.clone(), bytes);
        st.files.insert(
            format!("{archive}.sha256"),
            format!("{sum}  {archive}\n").into_bytes(),
        );
        st.files.insert(
            "bad.sha256".into(),
            format!("{}  {archive}\n", "0".repeat(64)).into_bytes(),
        );
        st.release_json = Some(json!({
            "tag_name": "v9.9.9",
            "assets": [
                { "name": archive, "browser_download_url": format!("{}/dl/{archive}", w.server.url) },
                { "name": format!("{archive}.sha256"), "browser_download_url": format!("{}/dl/bad.sha256", w.server.url) },
            ]
        }));
    }
    let err = update::update(&ctx, None, false).await.unwrap_err();
    assert!(err.to_string().contains("checksum"), "{err}");
    assert_eq!(std::fs::read(&ctx.exe).unwrap(), b"old binary");
    let err = update::auto_update(&ctx).await.unwrap_err();
    assert!(err.to_string().contains("checksum"), "{err}");
    update::update(&ctx, None, true).await.unwrap();
    assert_eq!(
        std::fs::read(&ctx.exe).unwrap(),
        b"old binary",
        "--check never installs"
    );

    w.server
        .state
        .lock()
        .unwrap()
        .release_json
        .as_mut()
        .unwrap()["assets"][1]["browser_download_url"] =
        json!(format!("{}/dl/{archive}.sha256", w.server.url));
    assert_eq!(
        update::auto_update(&ctx).await.unwrap().as_deref(),
        Some("9.9.9")
    );
    assert_eq!(std::fs::read(&ctx.exe).unwrap(), b"new binary");
    assert_eq!(
        std::fs::read(ctx.exe.with_file_name("phtt.prev")).unwrap(),
        b"old binary"
    );
    assert!(update::restart_service(&ctx).unwrap());
    assert!(w
        .system
        .commands
        .lock()
        .unwrap()
        .iter()
        .any(|c| c == "systemctl --user try-restart phtt.service"));

    w.server
        .state
        .lock()
        .unwrap()
        .release_json
        .as_mut()
        .unwrap()["tag_name"] = json!(format!("v{}", env!("CARGO_PKG_VERSION")));
    assert_eq!(
        update::auto_update(&ctx).await.unwrap(),
        None,
        "already current"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn uninstall_revokes_deletes_our_files_and_keeps_histories() {
    let w = World::new();
    w.write_session("a.jsonl", &[line("e1", recent(1), 10)]);
    let ctx = w.ctx();
    setup::setup(&ctx, &yes_args()).await.unwrap();

    commands::uninstall(&ctx, true, true).await.unwrap();
    assert_eq!(w.server.hits("DELETE /api/device"), 1);
    assert!(Credentials::load(&ctx.paths).unwrap().is_none());
    assert!(!w.home().join(".wakatime.cfg").exists());
    assert!(!ctx.paths.state_db().exists() && !ctx.paths.config_file().exists());
    assert!(!w.home().join(".config/systemd/user/phtt.service").exists());
    assert!(
        w.sessions().join("proj/a.jsonl").exists(),
        "agent histories are never deleted"
    );
}

#[test]
fn non_interactive_uninstall_without_yes_is_a_usage_error() {
    let w = World::new();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let err = rt
        .block_on(commands::uninstall(&w.ctx(), false, false))
        .unwrap_err();
    assert!(err.downcast_ref::<crate::UsageError>().is_some());
}
