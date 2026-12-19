use std::path::PathBuf;

use clap::{Args, Parser, Subcommand, ValueEnum};
use phtt_core::Agent;

#[derive(Debug, Parser)]
#[command(
    name = "phtt",
    version,
    about = "Purdue Hackers Usage collector: reports coding-agent token usage, nothing else"
)]
pub struct Cli {
    /// Keep config, credentials, state, and logs in DIR.
    #[arg(long, global = true, env = "PHTT_HOME", value_name = "DIR")]
    pub config_dir: Option<PathBuf>,
    /// Server to report to.
    #[arg(long, global = true, env = "PHTT_SERVER", value_name = "URL")]
    pub server: Option<String>,
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Detect agents, sign in, import history, and install the background service.
    Setup(SetupArgs),
    /// Run the collector in the foreground (the service runs this).
    Run {
        /// Scan once, upload, and exit.
        #[arg(long)]
        once: bool,
    },
    /// Show pairing, sources, queue, and service state.
    Status {
        #[arg(long)]
        json: bool,
    },
    /// Print the exact JSON body of the next upload. Nothing is sent.
    Preview {
        /// Records to include.
        #[arg(short = 'n', default_value_t = 10)]
        n: usize,
    },
    /// List or change the agents being collected.
    Sources {
        #[command(subcommand)]
        action: Option<SourcesAction>,
    },
    /// Stop uploading without uninstalling.
    Pause,
    /// Start uploading again.
    Resume,
    /// Check paths, permissions, server, clock, service, and token.
    Doctor,
    /// Opt-in agent completion hooks that make a running collector scan sooner.
    Hook {
        #[command(subcommand)]
        action: HookAction,
    },
    /// Replace this binary with a release from GitHub.
    Update {
        /// Release to install, for example 0.2.0. Default: latest.
        #[arg(long)]
        version: Option<String>,
        /// Only report whether a newer release exists.
        #[arg(long, conflicts_with_all = ["version", "auto"])]
        check: bool,
        /// Turn automatic updates on or off. The background collector checks once a day.
        #[arg(long, value_enum, conflicts_with = "version")]
        auto: Option<Toggle>,
    },
    /// Stop the service, revoke this device, and delete credentials.
    Uninstall {
        /// Also delete state and config. Agent histories are never touched.
        #[arg(long)]
        purge: bool,
        #[arg(long, short)]
        yes: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Toggle {
    On,
    Off,
}

#[derive(Debug, Subcommand)]
pub enum HookAction {
    /// Print a JSON snippet to merge by hand into the agent's own hook configuration.
    /// Nothing is written.
    Config {
        #[arg(value_enum)]
        target: HookTarget,
    },
    /// Ask a running collector to reconcile soon. The agent's hook payload is never read,
    /// nothing is uploaded, and it exits successfully even when the collector is not set up.
    Notify,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum HookTarget {
    Codex,
    ClaudeCode,
}

#[derive(Debug, Clone, Default, Args)]
pub struct SetupArgs {
    /// Accept defaults and never prompt.
    #[arg(long, short)]
    pub yes: bool,
    /// Agents to collect, comma separated.
    #[arg(long, value_delimiter = ',', value_parser = parse_agent)]
    pub sources: Option<Vec<Agent>>,
    /// How much existing history to import.
    #[arg(long, value_enum)]
    pub backfill: Option<Backfill>,
    /// Use an existing device token instead of signing in.
    #[arg(long, value_name = "DEVICE_TOKEN")]
    pub token: Option<String>,
    /// Device name shown on the dashboard.
    #[arg(long)]
    pub name: Option<String>,
    /// Do not install the background service.
    #[arg(long)]
    pub no_service: bool,
    /// Do not sign in.
    #[arg(long)]
    pub no_pair: bool,
    /// Leave ~/.wakatime.cfg alone. By default editor plugins are pointed here, and
    /// coding time stays off until you turn it on in the dashboard.
    #[arg(long)]
    pub no_coding_time: bool,
    /// Print the plan; write, pair, and install nothing.
    #[arg(long)]
    pub dry_run: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Backfill {
    None,
    #[value(name = "7d")]
    Days7,
    #[value(name = "30d")]
    Days30,
    All,
}

impl Backfill {
    pub fn since_ms(self, now_ms: i64) -> Option<i64> {
        const DAY: i64 = 86_400_000;
        match self {
            Backfill::None => Some(now_ms),
            Backfill::Days7 => Some(now_ms - 7 * DAY),
            Backfill::Days30 => Some(now_ms - 30 * DAY),
            Backfill::All => None,
        }
    }

    pub fn parse(text: &str) -> Option<Backfill> {
        Backfill::from_str(text.trim(), true).ok()
    }
}

#[derive(Debug, Subcommand)]
pub enum SourcesAction {
    List,
    Enable {
        #[arg(value_parser = parse_agent)]
        agent: Agent,
    },
    Disable {
        #[arg(value_parser = parse_agent)]
        agent: Agent,
    },
    /// Also read AGENT sessions from PATH.
    Add {
        #[arg(value_parser = parse_agent)]
        agent: Agent,
        path: PathBuf,
    },
    /// Detect agents again and scan now.
    Rescan,
}

pub fn parse_agent(text: &str) -> Result<Agent, String> {
    Agent::from_slug(text.trim()).ok_or_else(|| {
        let known: Vec<&str> = Agent::ALL.iter().map(|a| a.slug()).collect();
        format!(
            "unknown agent `{text}`; expected one of {}",
            known.join(", ")
        )
    })
}
