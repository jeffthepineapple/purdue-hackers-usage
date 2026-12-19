//! `phtt setup`. Every step converges, so running it again repairs without re-pairing or
//! re-importing.

use std::io::{BufRead, IsTerminal, Write};

use anyhow::{bail, Context, Result};
use phtt_core::wire::PairRequest;
use phtt_core::{Agent, Discovery};

use crate::api::{Api, CallError};
use crate::cli::{Backfill, SetupArgs};
use crate::config::{Config, Credentials};
use crate::engine;
use crate::health::source_health;
use crate::pair::IdClient;
use crate::service::{self, DryRunSystem, Platform, System};
use crate::store::Store;
use crate::ui;
use crate::upload::{Backoff, UploadError, Uploader};
use crate::{now_ms, Ctx};

pub const SHARED: &str = "\
What phtt shares, for each model call:
  time, agent, provider, model, and token counts (input, output, cache read,
  cache write, reasoning), plus this device's id and a one-way event id.
Never shared:
  prompts, responses, tool calls, file paths, project names, secrets, or transcripts.";

/// Reads answers from the terminal, or returns defaults when not interactive.
pub struct Prompter {
    input: Option<Box<dyn BufRead>>,
}

impl Prompter {
    pub fn new(interactive: bool) -> Prompter {
        Prompter {
            input: if interactive { terminal_input() } else { None },
        }
    }

    pub fn interactive(&self) -> bool {
        self.input.is_some()
    }

    pub fn ask(&mut self, question: &str, default: &str) -> String {
        let Some(input) = self.input.as_mut() else {
            return default.to_string();
        };
        print!("{question} [{default}]: ");
        let _ = std::io::stdout().flush();
        let mut line = String::new();
        match input.read_line(&mut line) {
            Ok(n) if n > 0 && !line.trim().is_empty() => line.trim().to_string(),
            _ => default.to_string(),
        }
    }

    pub fn confirm(&mut self, question: &str) -> bool {
        matches!(
            self.ask(question, "y").to_ascii_lowercase().as_str(),
            "y" | "yes"
        )
    }
}

/// Stdin when it is a terminal, else the controlling terminal (for `curl | sh` installs).
pub fn terminal_input() -> Option<Box<dyn BufRead>> {
    if std::io::stdin().is_terminal() {
        return Some(Box::new(std::io::BufReader::new(std::io::stdin())));
    }
    #[cfg(unix)]
    if let Ok(tty) = std::fs::File::open("/dev/tty") {
        if tty.is_terminal() {
            return Some(Box::new(std::io::BufReader::new(tty)));
        }
    }
    None
}

pub async fn setup(ctx: &Ctx, args: &SetupArgs) -> Result<()> {
    let dry = args.dry_run;
    let sys: &dyn System = if dry {
        &DryRunSystem
    } else {
        ctx.system.as_ref()
    };
    let mut prompt = Prompter::new(ctx.interactive && !args.yes);
    let existing = Config::load(&ctx.paths)?;
    let mut cfg = existing.clone().unwrap_or_default();
    if let Some(server) = &ctx.server_override {
        cfg.server = Some(server.trim_end_matches('/').to_string());
    }
    let server = ctx.server(&cfg);
    if dry {
        println!("Dry run: nothing is written, paired, or installed.\n");
    }

    if prompt.interactive() && !dry {
        crate::tui::splash();
    }
    println!("{}", ui::bold("Looking for coding agents..."));
    let discoveries = (ctx.discover)(&cfg.env(&ctx.base_env));
    print_discoveries(&discoveries);

    println!("\n{SHARED}\n");
    cfg.sources = choose_sources(args, existing.as_ref(), &discoveries, &mut prompt)?;
    let names: Vec<&str> = cfg.sources.iter().map(|a| a.slug()).collect();
    println!(
        "Collecting from: {}",
        if names.is_empty() {
            "nothing".to_string()
        } else {
            names.join(", ")
        }
    );
    if let Some(name) = &args.name {
        cfg.device_name = Some(name.clone());
    }
    let device_name = cfg.device_name.get_or_insert_with(hostname).clone();

    let api = Api::new(ctx.http.clone(), &server);
    let creds = pair_step(ctx, args, &api, sys, &device_name, &mut cfg).await?;

    if args.backfill.is_some() || existing.is_none() {
        let choice = match args.backfill {
            Some(b) => b,
            None => {
                let picked = if prompt.interactive() {
                    crate::tui::pick_backfill(Backfill::Days30)
                } else {
                    None
                };
                match picked {
                    Some(b) => b,
                    None => {
                        let answer =
                            prompt.ask("Import existing history: none, 7d, 30d, or all", "30d");
                        Backfill::parse(&answer)
                            .with_context(|| format!("unknown backfill `{answer}`"))?
                    }
                }
            }
        };
        cfg.backfill_since_ms = choice.since_ms(now_ms());
    }

    if dry {
        println!("\nWould save {}", ctx.paths.config_file().display());
        println!(
            "Would import history {}",
            describe_cutoff(cfg.backfill_since_ms)
        );
    } else {
        cfg.save(&ctx.paths)?;
        let mut store = Store::open(&ctx.paths.state_db())?;
        if creds.is_some() {
            store.set_revoked(false)?;
        }
        import(ctx, &cfg, &mut store)?;
    }

    let service_state = match args.no_service {
        true => "not installed (--no-service)".to_string(),
        false => match install_service(ctx, sys) {
            state if dry && state == "installed" => "would be installed".to_string(),
            state => state,
        },
    };

    let coding_state = coding_time_step(ctx, args, &server, creds.as_ref());

    if !dry {
        if let Some(creds) = &creds {
            verify(ctx, &cfg, &api, creds).await?;
        }
    }

    println!(
        "{}",
        if dry {
            "\nDry run complete. Nothing was changed."
        } else {
            "\nDone."
        }
    );
    println!("  server     {server}");
    println!("  device     {device_name}");
    println!("  sources    {}", names.join(", "));
    println!("  history    {}", describe_cutoff(cfg.backfill_since_ms));
    println!("  service    {service_state}");
    println!("  coding     {coding_state}");
    match &creds {
        Some(_) => println!("  dashboard  {server}/"),
        None if dry && !args.no_pair => {
            println!("  pairing    would sign in with Purdue Hackers ID")
        }
        None => println!("  pairing    not paired; run `phtt setup` again to sign in"),
    }
    Ok(())
}

/// Points WakaTime plugins at this server with the device token, so there is no key to make.
fn coding_time_step(
    ctx: &Ctx,
    args: &SetupArgs,
    server: &str,
    creds: Option<&Credentials>,
) -> String {
    if args.no_coding_time {
        return "left alone (--no-coding-time)".into();
    }
    let path = crate::wakatime::config_path(ctx);
    let Some(creds) = creds else {
        return "needs pairing first".into();
    };
    if args.dry_run {
        return format!("would set up {}", path.display());
    }
    let url = format!("{}/api/coding", server.trim_end_matches('/'));
    match crate::wakatime::install(&path, &url, &creds.device_token) {
        Ok(crate::wakatime::Outcome::Written) => {
            format!(
                "editors set up in {}; turn it on in the dashboard",
                path.display()
            )
        }
        Ok(crate::wakatime::Outcome::Kept) => {
            format!(
                "{} already has its own WakaTime settings; kept",
                path.display()
            )
        }
        Err(e) => format!("not set up ({e:#})"),
    }
}

fn print_discoveries(discoveries: &[Discovery]) {
    for d in discoveries {
        if d.found() {
            let hosts = if d.hosts.is_empty() {
                String::new()
            } else {
                format!(", via {}", d.hosts.join(", "))
            };
            println!(
                "  found      {:<12} {} session files{hosts}",
                d.agent.display_name(),
                d.session_files
            );
        } else {
            println!("  not found  {}", d.agent.display_name());
        }
    }
}

fn choose_sources(
    args: &SetupArgs,
    existing: Option<&Config>,
    discoveries: &[Discovery],
    prompt: &mut Prompter,
) -> Result<Vec<Agent>> {
    if let Some(sources) = &args.sources {
        return Ok(dedup(sources.clone()));
    }
    let found: Vec<Agent> = discoveries
        .iter()
        .filter(|d| d.found())
        .map(|d| d.agent)
        .collect();
    let default = match existing {
        Some(cfg) => cfg.sources.clone(),
        // With nothing installed yet, enable everything so an agent installed later is picked up.
        None if found.is_empty() => Agent::ALL.to_vec(),
        None => found,
    };
    if prompt.interactive() {
        if let Some(picked) = crate::tui::pick_sources(discoveries, &default) {
            return Ok(dedup(picked));
        }
    }
    let default_text: Vec<&str> = default.iter().map(|a| a.slug()).collect();
    let answer = prompt.ask(
        "Sources to collect (comma separated)",
        &default_text.join(","),
    );
    let chosen = answer
        .split(',')
        .filter(|s| !s.trim().is_empty())
        .map(crate::cli::parse_agent)
        .collect::<Result<Vec<_>, _>>()
        .map_err(crate::UsageError)?;
    Ok(dedup(chosen))
}

fn dedup(mut agents: Vec<Agent>) -> Vec<Agent> {
    agents.sort();
    agents.dedup();
    agents
}

/// Returns the credentials to upload with, pairing only when there are no working ones.
async fn pair_step(
    ctx: &Ctx,
    args: &SetupArgs,
    api: &Api,
    sys: &dyn System,
    device_name: &str,
    cfg: &mut Config,
) -> Result<Option<Credentials>> {
    if let Some(token) = &args.token {
        let creds = Credentials {
            device_id: None,
            device_token: token.trim().to_string(),
        };
        if args.dry_run {
            println!("Would store the given device token");
            return Ok(Some(creds));
        }
        match api.ping(&creds.device_token).await {
            Err(CallError::Unauthorized) => bail!("the server rejected the given device token"),
            Err(CallError::Transient(e)) => {
                println!("Could not check the token now ({e}); keeping it")
            }
            _ => {}
        }
        creds.save(&ctx.paths)?;
        println!("Stored the given device token.");
        return Ok(Some(creds));
    }

    let current = Credentials::load(&ctx.paths)?;
    if let Some(creds) = &current {
        match api.ping(&creds.device_token).await {
            Ok(()) => {
                println!("Already paired with {}.", api.server());
                return Ok(current);
            }
            Err(CallError::Unauthorized) => {
                println!("This device's pairing was revoked; signing in again.")
            }
            Err(e) => {
                println!("Could not check the existing pairing ({e}); keeping it.");
                return Ok(current);
            }
        }
    }
    if args.no_pair {
        println!("Skipping sign-in (--no-pair).");
        return Ok(current);
    }
    if args.dry_run {
        println!(
            "Would sign in with Purdue Hackers ID at {} and pair with {}",
            ctx.id_base,
            api.server()
        );
        return Ok(None);
    }

    let mut id = IdClient::new(ctx.http.clone(), &ctx.id_base);
    id.second = ctx.id_second;
    let code = id.start().await?;
    println!("\nSign in with Purdue Hackers ID to link this device:");
    println!("  {}", code.link());
    println!("  code: {}\n", code.user_code);
    sys.open_url(code.link());
    println!("Waiting for approval in the browser...");
    let id_token = id.wait(&code).await?;
    let request = PairRequest {
        id_token,
        device_name: device_name.to_string(),
        platform: ctx.platform.slug().to_string(),
        cli_version: env!("CARGO_PKG_VERSION").to_string(),
    };
    let paired = api
        .pair(&request)
        .await
        .map_err(|e| anyhow::anyhow!("pairing failed: {e}"))?;
    drop(request);
    let creds = Credentials {
        device_id: Some(paired.device_id.clone()),
        device_token: paired.device_token,
    };
    creds.save(&ctx.paths)?;
    cfg.device_id = Some(paired.device_id);
    println!("Paired as {}.", paired.user.name);
    Ok(Some(creds))
}

fn import(ctx: &Ctx, cfg: &Config, store: &mut Store) -> Result<()> {
    println!(
        "\nImporting history {}...",
        describe_cutoff(cfg.backfill_since_ms)
    );
    let env = cfg.env(&ctx.base_env);
    // Redrawn progress only makes sense on a terminal; piped installers get the final line.
    let live = std::io::stdout().is_terminal();
    let report = engine::scan_all(
        store,
        &ctx.enabled_adapters(cfg),
        &env,
        crate::daemon::scan_options(cfg),
        &mut |records, bytes| {
            if live {
                print!("\r  {records} records, {:.1} MB read", bytes as f64 / 1e6);
                let _ = std::io::stdout().flush();
            }
        },
    )?;
    println!(
        "{}  {} records, {:.1} MB read, {} queued for upload",
        if live { "\r" } else { "" },
        report.records(),
        report.bytes() as f64 / 1e6,
        store.pending()?
    );
    for (agent, scan) in &report.agents {
        if let Some(error) = &scan.error {
            println!("  {}: {error}", agent.display_name());
        }
    }
    Ok(())
}

fn install_service(ctx: &Ctx, sys: &dyn System) -> String {
    let spec = ctx.service_spec();
    if sys.query(&service::manager_probe(ctx.platform)).is_none() {
        println!("\n{}", service::manual_supervision_help(&spec));
        return "not installed (no service manager)".into();
    }
    println!("\nInstalling the background service...");
    match service::execute(sys, &service::install_plan(ctx.platform, &spec)) {
        Ok(()) => {
            if ctx.platform == Platform::Linux {
                println!("  To keep collecting after you log out: loginctl enable-linger $USER");
            }
            "installed".into()
        }
        Err(e) => {
            println!("  Could not install the service: {e:#}");
            println!("{}", service::manual_supervision_help(&spec));
            "failed; see above".into()
        }
    }
}

async fn verify(ctx: &Ctx, cfg: &Config, api: &Api, creds: &Credentials) -> Result<()> {
    let store = Store::open(&ctx.paths.state_db())?;
    let sources = source_health(
        cfg,
        &ctx.adapters(),
        &cfg.env(&ctx.base_env),
        &store,
        now_ms(),
    )?;
    let mut up = Uploader::new(api.clone(), creds.device_token.clone());
    print!("\nChecking that the server accepts this device... ");
    let _ = std::io::stdout().flush();
    match up
        .heartbeat(&store, sources, &mut Backoff::standard(), 4)
        .await
    {
        Ok(()) => {
            store.set_last_upload_ms(now_ms())?;
            println!("ok");
            Ok(())
        }
        Err(UploadError::Revoked) => {
            println!("rejected");
            bail!("the server rejected this device's token; run `phtt setup` again to sign in")
        }
        Err(e) => {
            println!("failed");
            bail!("the server did not acknowledge this device: {e}")
        }
    }
}

fn describe_cutoff(since_ms: Option<i64>) -> String {
    match since_ms {
        None => "from the beginning".into(),
        Some(ms) => {
            let days = (now_ms() - ms) / 86_400_000;
            if days <= 0 {
                "from now on (no backfill)".into()
            } else {
                format!("from the last {days} days")
            }
        }
    }
}

/// On macOS, `hostname` follows whatever name the network assigns (DHCP or reverse DNS on
/// enterprise networks, e.g. `pal-nat186-18-26.itap.purdue.edu`), so prefer the Computer Name
/// the user chose in System Settings.
#[cfg(target_os = "macos")]
fn macos_computer_name() -> Option<String> {
    let out = std::process::Command::new("scutil")
        .args(["--get", "ComputerName"])
        .output()
        .ok()?;
    out.status.success().then_some(())?;
    Some(String::from_utf8_lossy(&out.stdout).trim().to_string()).filter(|s| !s.is_empty())
}

#[cfg(not(target_os = "macos"))]
fn macos_computer_name() -> Option<String> {
    None
}

pub fn hostname() -> String {
    macos_computer_name()
        .or_else(|| std::fs::read_to_string("/etc/hostname").ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| std::env::var("COMPUTERNAME").ok())
        .or_else(|| std::env::var("HOSTNAME").ok())
        .or_else(|| {
            let out = std::process::Command::new("hostname").output().ok()?;
            Some(String::from_utf8_lossy(&out.stdout).trim().to_string()).filter(|s| !s.is_empty())
        })
        // The server caps device names at 64 characters.
        .map(|s| s.chars().take(64).collect())
        .unwrap_or_else(|| "device".into())
}
