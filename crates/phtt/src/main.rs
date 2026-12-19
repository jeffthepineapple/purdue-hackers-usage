use std::io::IsTerminal;
use std::process::ExitCode;
use std::time::Duration;

use clap::Parser;
use phtt::cli::{Cli, Command, HookAction};
use phtt::daemon::hook;
use phtt::paths::Paths;
use phtt::service::{Platform, RealSystem};
use phtt::{commands, daemon, setup, update, Ctx, UsageError};
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::{EnvFilter, Layer};

fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) if e.downcast_ref::<UsageError>().is_some() => {
            eprintln!("error: {e}");
            ExitCode::from(2)
        }
        Err(e) => {
            eprintln!("error: {e:#}");
            ExitCode::FAILURE
        }
    }
}

/// Hook commands run on every agent turn, so they skip logging, the context, and the runtime.
fn run_hook(action: &HookAction, config_dir: Option<&std::path::Path>) -> anyhow::Result<()> {
    match action {
        HookAction::Notify => {
            if let Ok(paths) = Paths::resolve(config_dir) {
                hook::notify(&paths);
            }
            Ok(())
        }
        HookAction::Config { target } => {
            let paths = Paths::resolve(config_dir)?;
            let exe = std::env::current_exe()?;
            #[cfg(windows)]
            if matches!(target, phtt::cli::HookTarget::Codex)
                && (exe.to_string_lossy().contains(['%', '!'])
                    || (paths.overridden
                        && paths.config_dir.to_string_lossy().contains(['%', '!'])))
            {
                anyhow::bail!("Codex's default Windows shell expands % and ! in hook paths");
            }
            #[cfg(unix)]
            let exe = std::fs::canonicalize(&exe).unwrap_or(exe);
            let snippet = hook::config(
                *target,
                &exe,
                paths.overridden.then_some(paths.config_dir.as_path()),
            );
            println!("{}", serde_json::to_string_pretty(&snippet)?);
            Ok(())
        }
    }
}

fn run(cli: Cli) -> anyhow::Result<()> {
    if let Command::Hook { action } = &cli.command {
        return run_hook(action, cli.config_dir.as_deref());
    }
    let paths = Paths::resolve(cli.config_dir.as_deref())?;
    // Read-only commands and uninstall (which may delete the log directory) log nowhere.
    let logs = match &cli.command {
        Command::Setup(args) => !args.dry_run,
        Command::Run { .. }
        | Command::Sources { .. }
        | Command::Pause
        | Command::Resume
        | Command::Update { .. } => true,
        Command::Status { .. }
        | Command::Preview { .. }
        | Command::Doctor
        | Command::Hook { .. }
        | Command::Uninstall { .. } => false,
    };
    let _log_guard = logs
        .then(|| init_logging(&paths, matches!(cli.command, Command::Run { .. })))
        .flatten();
    let ctx = context(paths, cli.server)?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async {
        match cli.command {
            Command::Setup(args) => setup::setup(&ctx, &args).await,
            Command::Run { once: true } => daemon::run_once(&ctx).await,
            Command::Run { once: false } => daemon::run_forever(&ctx).await,
            Command::Status { json } => commands::status(&ctx, json),
            Command::Preview { n } => commands::preview(&ctx, n),
            Command::Sources { action } => commands::sources(&ctx, action),
            Command::Pause => commands::set_paused(&ctx, true).await,
            Command::Resume => commands::set_paused(&ctx, false).await,
            Command::Doctor => commands::doctor(&ctx).await,
            Command::Hook { .. } => unreachable!("hook commands return before the runtime starts"),
            Command::Update {
                version,
                check,
                auto: Some(toggle),
                ..
            } => {
                let _ = (version, check);
                update::set_auto(&ctx, toggle == phtt::cli::Toggle::On)
            }
            Command::Update { version, check, .. } => {
                update::update(&ctx, version.as_deref(), check).await
            }
            Command::Uninstall { purge, yes } => commands::uninstall(&ctx, purge, yes).await,
        }
    })
}

fn context(paths: Paths, server_override: Option<String>) -> anyhow::Result<Ctx> {
    let platform = Platform::current();
    let system = RealSystem;
    let uid = if platform == Platform::Macos {
        use phtt::service::System;
        system
            .query(&["id".to_string(), "-u".to_string()])
            .map(|s| s.trim().to_string())
            .unwrap_or_default()
    } else {
        String::new()
    };
    let windows_user = match (std::env::var("USERDOMAIN"), std::env::var("USERNAME")) {
        (Ok(domain), Ok(user)) => format!("{domain}\\{user}"),
        (_, Ok(user)) => user,
        _ => String::new(),
    };
    let exe = std::env::current_exe()?;
    Ok(Ctx {
        paths,
        base_env: phtt_core::Env::from_process(),
        adapters: phtt_adapters::all(),
        discover: Box::new(phtt_adapters::discover_all),
        server_override,
        id_base: env_or("PHTT_ID_BASE", phtt_core::consts::ID_ISSUER),
        release_api: env_or("PHTT_RELEASE_BASE", phtt::GITHUB_API),
        system: Box::new(system),
        interactive: std::io::stdin().is_terminal() || setup::terminal_input().is_some(),
        exe: std::fs::canonicalize(&exe).unwrap_or(exe),
        platform,
        http: phtt::api::http_client(),
        id_second: Duration::from_secs(1),
        uid,
        windows_user,
    })
}

fn env_or(key: &str, default: &str) -> String {
    std::env::var(key)
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| default.to_string())
}

/// Logs to a daily-rotated file in the state directory, and to stderr for `phtt run`.
/// Nothing logged anywhere carries transcript text, tokens, or session file paths.
fn init_logging(
    paths: &Paths,
    foreground_service: bool,
) -> Option<tracing_appender::non_blocking::WorkerGuard> {
    let filter = || EnvFilter::try_from_env("PHTT_LOG").unwrap_or_else(|_| EnvFilter::new("info"));
    std::fs::create_dir_all(paths.log_dir()).ok()?;
    let appender = tracing_appender::rolling::Builder::new()
        .rotation(tracing_appender::rolling::Rotation::DAILY)
        .filename_prefix("phtt")
        .filename_suffix("log")
        .max_log_files(7)
        .build(paths.log_dir())
        .ok()?;
    let (writer, guard) = tracing_appender::non_blocking(appender);
    let file_layer = tracing_subscriber::fmt::layer()
        .with_ansi(false)
        .with_writer(writer)
        .with_filter(filter());
    let stderr_layer = foreground_service.then(|| {
        tracing_subscriber::fmt::layer()
            .with_writer(std::io::stderr)
            .with_filter(filter())
    });
    tracing_subscriber::registry()
        .with(file_layer)
        .with(stderr_layer)
        .init();
    Some(guard)
}
