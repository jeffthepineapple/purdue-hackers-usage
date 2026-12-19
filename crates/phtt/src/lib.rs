//! The `phtt` collector: reads local agent session files and reports token usage only.

pub mod api;
pub mod cli;
pub mod commands;
pub mod config;
pub mod daemon;
pub mod engine;
pub mod health;
pub mod pair;
pub mod paths;
pub mod service;
pub mod setup;
pub mod store;
pub mod tui;
pub mod ui;
pub mod update;
pub mod upload;
pub mod wakatime;

#[cfg(test)]
mod e2e_tests;

use std::path::PathBuf;
use std::time::Duration;

use phtt_core::{Adapter, Discovery, Env};

use crate::config::Config;
use crate::paths::Paths;
use crate::service::{Platform, ServiceSpec, System};

pub const GITHUB_API: &str = "https://api.github.com";
pub const RELEASE_REPO: &str = "jeffthepineapple/purdue-hackers-usage";

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// A mistake in how the command was invoked. Exits with status 2 like clap's own errors.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct UsageError(pub String);

pub type DiscoverFn = Box<dyn Fn(&Env) -> Vec<Discovery> + Send + Sync>;

/// Everything a command touches outside its arguments. The binary builds it from the process;
/// tests build it from temp directories, fake adapters, and a local fake server.
pub struct Ctx {
    pub paths: Paths,
    pub base_env: Env,
    pub adapters: Vec<Box<dyn Adapter>>,
    pub discover: DiscoverFn,
    /// `--server` or `PHTT_SERVER`; wins over the configured server.
    pub server_override: Option<String>,
    pub id_base: String,
    pub release_api: String,
    pub system: Box<dyn System>,
    pub interactive: bool,
    pub exe: PathBuf,
    pub platform: Platform,
    pub http: reqwest::Client,
    /// Length of one OAuth polling second; shortened in tests.
    pub id_second: Duration,
    pub uid: String,
    pub windows_user: String,
}

impl Ctx {
    pub fn server(&self, cfg: &Config) -> String {
        cfg.server_url(self.server_override.as_deref())
    }

    pub fn adapters(&self) -> Vec<&dyn Adapter> {
        self.adapters.iter().map(|a| a.as_ref()).collect()
    }

    pub fn enabled_adapters(&self, cfg: &Config) -> Vec<&dyn Adapter> {
        self.adapters
            .iter()
            .map(|a| a.as_ref())
            .filter(|a| cfg.enabled(a.agent()))
            .collect()
    }

    pub fn service_spec(&self) -> ServiceSpec {
        let home = &self.base_env.home;
        let unit_dir = match self.platform {
            Platform::Macos => home.join("Library/LaunchAgents"),
            _ => self
                .base_env
                .var("XDG_CONFIG_HOME")
                .map_or_else(|| home.join(".config"), PathBuf::from)
                .join("systemd/user"),
        };
        ServiceSpec {
            exe: self.exe.clone(),
            config_dir: self.paths.overridden.then(|| self.paths.config_dir.clone()),
            log_dir: self.paths.log_dir(),
            unit_dir,
            task_xml: self.paths.config_dir.join("phtt-task.xml"),
            windows_user: self.windows_user.clone(),
            uid: self.uid.clone(),
        }
    }
}
